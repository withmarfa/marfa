use std::sync::Arc;

use serde_json::{Value, json};

use crate::model::{BlockedReason, Item, Verdict, WriteKind};
use crate::scripted::{self, Answer, Scripted, certified};
use crate::stop_tests::{copy, holding_a_catalog};
use crate::store::restored::Base;
use crate::{Core, store};

const ITEM: &str = "01a1f3ff-ea0f-7520-83bc-0e845f473eed";
const AT: &str = "2026-01-01T00:00:00Z";

fn door() -> String {
    format!("/items/{ITEM}")
}

fn wire(version: i64, title: &str, state: &str) -> Value {
    json!({
        "id": ITEM, "type": "core.note",
        "properties": { "title": title, "body": "" },
        "state": state, "tier": "library", "version": version, "schema_version": 1,
        "source": "test", "occurred_at": AT, "created_at": AT, "updated_at": AT, "last_activity_at": AT,
    })
}

fn item(version: i64, title: &str) -> Item {
    Item::from_wire(
        serde_json::from_value(wire(version, title, "active")).unwrap(),
        Vec::new(),
    )
    .unwrap()
}

fn print(title: &str) -> String {
    item(1, title).fingerprint().unwrap()
}

fn read(version: i64, title: &str, state: &str) -> Answer {
    certified(scripted::json(
        200,
        &json!({ "item": wire(version, title, state), "metadata": { "tags": [] }, "listed": true })
            .to_string(),
    ))
}

fn history(versions: &[(i64, &str)]) -> Answer {
    let data: Vec<Value> = versions
        .iter()
        .map(|(version, title)| {
            let mut snapshot = wire(*version, title, "active");
            snapshot["fingerprint"] = print(title).into();
            snapshot
        })
        .collect();
    certified(scripted::json(
        200,
        &json!({ "data": data, "next_cursor": null }).to_string(),
    ))
}

fn written(version: i64, title: &str) -> Answer {
    certified(scripted::json(
        200,
        &json!({ "item": wire(version, title, "active") }).to_string(),
    ))
}

fn copy_written(id: &str) -> Answer {
    let mut copy = wire(1, "mine", "active");
    copy["id"] = id.into();
    certified(scripted::json(201, &json!({ "item": copy }).to_string()))
}

/// A copy that held `held` where the server, when compared, held `server`: one recovery edit, blocked `server_restored`.
fn kept(server: &Scripted, held: Item, at_compare: Item) -> (Arc<Core>, String) {
    let core = copy(server);
    holding_a_catalog(&core);
    {
        let conn = core.conn().unwrap();
        let catalog = crate::catalog::load(&conn).unwrap();
        store::put_server_item(&conn, &at_compare.as_wire(), Some(&[]), &catalog).unwrap();
        crate::restored::keep(
            &conn,
            &catalog,
            Some(crate::restored::Lost::updating(held, at_compare)),
        )
        .unwrap();
    }
    let queue = core.queue().unwrap();
    assert_eq!(queue.len(), 1, "{queue:?}");
    assert_eq!(queue[0].kind, WriteKind::UpdateItem);
    assert_eq!(
        queue[0].blocked_reason(),
        Some(BlockedReason::ServerRestored)
    );
    let id = queue[0].id.clone();
    (core, id)
}

/// This device's answered edit, kept as a receipt: `version` with `title`'s fingerprint, made on `base`.
fn answered_edit(core: &Core, write: &str, version: i64, title: &str, base: Base) {
    let (kind, base_version, base_print) = match base {
        Base::Absent => ("absent", None, None),
        Base::Proven {
            version,
            fingerprint,
        } => ("proven", Some(version), Some(fingerprint)),
        Base::Unproven => ("unproven", None, None),
    };
    core.conn()
        .unwrap()
        .execute(
            "INSERT INTO answer_receipts
               (write_id, subject, id, version, updated_at, removal, answered_at, seen,
                fingerprint, kind, base, base_version, base_fingerprint)
             VALUES (?1, 'item', ?2, ?3, ?4, 0, ?5, 1, ?6, 'update_item', ?7, ?8, ?9)",
            rusqlite::params![
                write,
                ITEM,
                version,
                AT,
                store::now_millis(),
                print(title),
                kind,
                base_version,
                base_print
            ],
        )
        .unwrap();
}

fn proven(version: i64, title: &str) -> Base {
    Base::Proven {
        version,
        fingerprint: print(title),
    }
}

fn sent(server: &Scripted, method: &str, path: &str) -> Vec<(String, Value, Option<String>)> {
    server
        .seen(path)
        .into_iter()
        .filter(|seen| seen.method == method)
        .map(|seen| {
            (
                seen.query,
                serde_json::from_slice(&seen.body).unwrap(),
                seen.idempotency_key,
            )
        })
        .collect()
}

fn verdict(core: &Core, id: &str) -> (Option<Verdict>, Option<String>) {
    let row = store::queued_write(&core.conn().unwrap(), id)
        .unwrap()
        .unwrap();
    (row.verdict, row.reason)
}

#[test]
fn a_release_puts_the_copy_back_with_one_exact_edit_where_the_server_holds_the_earliest_base() {
    let server = Scripted::start();
    let (core, write) = kept(&server, item(2, "mine"), item(1, "base"));
    answered_edit(&core, "w1", 2, "mine", proven(1, "base"));
    server.on(
        &door(),
        vec![
            read(1, "base", "active"),
            written(2, "mine"),
            read(2, "mine", "active"),
        ],
    );
    server.on(&format!("{}/versions", door()), vec![history(&[])]);

    assert!(core.release(&write).unwrap());
    core.drain().unwrap();

    let patches = sent(&server, "PATCH", &door());
    assert_eq!(patches.len(), 1, "{:?}", server.paths());
    let (query, body, _) = &patches[0];
    assert_eq!(query, "", "an exact recovery edit names no conflict");
    assert_eq!(body["version"], 1);
    assert_eq!(body["fingerprint"], print("base"));
    assert_eq!(body["version_match"], "exact");
    assert_eq!(body["properties_mode"], "replace");
    assert_eq!(body["properties"]["title"], "mine");
    assert_eq!(verdict(&core, &write).0, Some(Verdict::Accepted));
}

#[test]
fn a_release_after_a_second_restore_sends_one_exact_edit_on_the_base_the_first_release_was_made_on()
{
    let server = Scripted::start();
    let (core, write) = kept(&server, item(3, "mine, later"), item(1, "base"));
    answered_edit(&core, "w1", 2, "mine", proven(1, "base"));
    // The first release, made again on the version the first restore held.
    answered_edit(&core, "w2", 2, "mine", proven(1, "base"));
    answered_edit(&core, "w3", 3, "mine, later", proven(2, "mine"));
    server.on(
        &door(),
        vec![
            read(1, "base", "active"),
            written(2, "mine, later"),
            read(2, "mine, later", "active"),
        ],
    );
    server.on(&format!("{}/versions", door()), vec![history(&[])]);

    assert!(core.release(&write).unwrap());
    core.drain().unwrap();

    let patches = sent(&server, "PATCH", &door());
    assert_eq!(patches.len(), 1, "{:?}", server.paths());
    assert_eq!(patches[0].1["version"], 1);
    assert_eq!(patches[0].1["fingerprint"], print("base"));
    assert_eq!(patches[0].1["version_match"], "exact");
    assert!(sent(&server, "POST", "/items").is_empty());
}

#[test]
fn a_release_asks_the_server_to_merge_where_its_history_holds_the_base_another_writer_moved_on_from()
 {
    let server = Scripted::start();
    let (core, write) = kept(&server, item(2, "mine"), item(2, "theirs"));
    answered_edit(&core, "w1", 2, "mine", proven(1, "base"));
    server.on(
        &door(),
        vec![
            read(2, "theirs", "active"),
            written(3, "merged"),
            read(3, "merged", "active"),
        ],
    );
    server.on(
        &format!("{}/versions", door()),
        vec![history(&[(1, "base")])],
    );

    core.release(&write).unwrap();
    core.drain().unwrap();

    let patches = sent(&server, "PATCH", &door());
    assert_eq!(patches.len(), 1, "{:?}", server.paths());
    let (query, body, _) = &patches[0];
    assert_eq!(query, "", "a merge is sent unresolved");
    assert_eq!(body["version"], 1);
    assert_eq!(body["fingerprint"], print("base"));
    assert!(body.get("version_match").is_none());
    assert_eq!(body["properties"]["title"], "mine");
    assert_eq!(verdict(&core, &write).0, Some(Verdict::Accepted));
    assert!(
        store::restored::recovery(&core.conn().unwrap(), &write)
            .unwrap()
            .is_none(),
        "a merged recovery edit is done"
    );
    let held = core.get(ITEM).unwrap().unwrap();
    assert_eq!(held.version, 3);
    assert_eq!(held.properties["title"], "merged");
    assert!(core.queue().unwrap().iter().all(|row| row.id == write));
}

#[test]
fn a_release_keeps_a_conflicted_copy_where_the_base_is_unproven_or_the_chain_broken() {
    for (receipts, label) in [
        (vec![], "no answer kept"),
        (vec![("w1", 2, "mine", Base::Unproven)], "an unproven base"),
        (
            vec![
                ("w1", 2, "middle", proven(1, "base")),
                ("w2", 4, "mine", proven(3, "elsewhere")),
            ],
            "a chain broken in the middle with a proven earliest base",
        ),
    ] {
        let server = Scripted::start();
        let (core, write) = kept(&server, item(2, "mine"), item(1, "base"));
        for (id, version, title, base) in receipts {
            answered_edit(&core, id, version, title, base);
        }
        server.on(
            &door(),
            vec![read(1, "base", "active"), read(1, "base", "active")],
        );
        server.on(&format!("{}/versions", door()), vec![history(&[])]);
        let copy_id = store::restored::recovery(&core.conn().unwrap(), &write)
            .unwrap()
            .unwrap()
            .copy_id;
        server.on("/items", vec![copy_written(&copy_id)]);

        core.release(&write).unwrap();
        core.drain().unwrap();

        assert!(sent(&server, "PATCH", &door()).is_empty(), "{label}");
        let posts = sent(&server, "POST", "/items");
        assert_eq!(posts.len(), 1, "{label}: {:?}", server.paths());
        assert_eq!(posts[0].1["conflicted_copy_of"], ITEM, "{label}");
        assert_eq!(posts[0].1["id"], copy_id, "{label}");
        assert_eq!(posts[0].1["properties"]["title"], "mine", "{label}");
        assert_eq!(
            verdict(&core, &write).0,
            Some(Verdict::Conflicted),
            "{label}"
        );
    }
}

fn copy_id(core: &Core, write: &str) -> String {
    store::restored::recovery(&core.conn().unwrap(), write)
        .unwrap()
        .unwrap()
        .copy_id
}

#[test]
fn a_release_sends_nothing_where_the_server_holds_the_copy_s_content_at_another_version() {
    let server = Scripted::start();
    let (core, write) = kept(&server, item(2, "mine"), item(1, "base"));
    server.on(&door(), vec![read(7, "mine", "active")]);

    core.release(&write).unwrap();
    core.drain().unwrap();

    assert!(sent(&server, "PATCH", &door()).is_empty());
    assert!(sent(&server, "POST", "/items").is_empty());
    assert_eq!(verdict(&core, &write).0, Some(Verdict::Accepted));
    assert_eq!(core.get(ITEM).unwrap().unwrap().version, 7);
}

#[test]
fn an_exact_edit_the_item_changed_under_ends_in_a_copy_asked_under_a_fresh_key() {
    let server = Scripted::start();
    let (core, write) = kept(&server, item(2, "mine"), item(1, "base"));
    answered_edit(&core, "w1", 2, "mine", proven(1, "base"));
    let conflict = certified(scripted::json(
        409,
        &json!({ "error": { "code": "version_conflict", "message": "scripted" },
                 "current": wire(2, "theirs", "active") })
        .to_string(),
    ));
    server.on(
        &door(),
        vec![
            read(1, "base", "active"),
            conflict,
            read(2, "theirs", "active"),
        ],
    );
    server.on(&format!("{}/versions", door()), vec![history(&[])]);
    server.on("/items", vec![copy_written(&copy_id(&core, &write))]);

    core.release(&write).unwrap();
    core.drain().unwrap();
    core.drain().unwrap();

    let patches = sent(&server, "PATCH", &door());
    let posts = sent(&server, "POST", "/items");
    assert_eq!(patches.len(), 1, "an edit is never tried twice");
    assert_eq!(posts.len(), 1, "{:?}", server.paths());
    assert_eq!(posts[0].1["conflicted_copy_of"], ITEM);
    assert_ne!(
        posts[0].2, patches[0].2,
        "the copy went under the refused key"
    );
    assert_eq!(verdict(&core, &write).0, Some(Verdict::Conflicted));
}

#[test]
fn an_exact_edit_refused_where_the_server_has_not_filled_its_fingerprint_goes_again_rather_than_as_a_copy()
 {
    let server = Scripted::start();
    let (core, write) = kept(&server, item(2, "mine"), item(1, "base"));
    answered_edit(&core, "w1", 2, "mine", proven(1, "base"));
    let mut current = wire(1, "base", "active");
    current["fingerprint"] = Value::Null;
    let unfilled = certified(scripted::json(
        409,
        &json!({ "error": { "code": "ancestor_unavailable", "message": "scripted" },
                 "current": current })
        .to_string(),
    ));
    server.on(
        &door(),
        vec![
            read(1, "base", "active"),
            unfilled,
            read(1, "base", "active"),
            written(2, "mine"),
            read(2, "mine", "active"),
        ],
    );
    server.on(
        &format!("{}/versions", door()),
        vec![history(&[]), history(&[])],
    );

    core.release(&write).unwrap();
    core.drain().unwrap();
    assert_eq!(
        verdict(&core, &write),
        (None, None),
        "the edit was not sent again"
    );
    core.drain().unwrap();

    let patches = sent(&server, "PATCH", &door());
    assert_eq!(patches.len(), 2, "{:?}", server.paths());
    for (_, body, _) in &patches {
        assert_eq!(
            (
                &body["version"],
                &body["fingerprint"],
                &body["version_match"]
            ),
            (&json!(1), &json!(print("base")), &json!("exact"))
        );
    }
    assert_ne!(
        patches[0].2, patches[1].2,
        "the edit went under the refused key"
    );
    assert!(
        sent(&server, "POST", "/items").is_empty(),
        "a copy was asked for"
    );
    assert_eq!(verdict(&core, &write).0, Some(Verdict::Accepted));
}

#[test]
fn a_release_makes_the_item_again_only_where_no_item_holds_its_id() {
    let server = Scripted::start();
    let (core, write) = kept(&server, item(2, "mine"), item(1, "base"));
    server.on(
        &door(),
        vec![
            certified(scripted::refusal(404, "item_not_found")),
            read(1, "mine", "active"),
        ],
    );
    server.on("/items", vec![written(1, "mine")]);

    core.release(&write).unwrap();
    core.drain().unwrap();

    let posts = sent(&server, "POST", "/items");
    assert_eq!(posts.len(), 1, "{:?}", server.paths());
    assert_eq!(posts[0].1["mode"], "create_only");
    assert_eq!(posts[0].1["id"], ITEM);
    assert!(posts[0].1.get("conflicted_copy_of").is_none());
}

#[test]
fn a_copy_refused_id_reused_is_asked_again_under_a_fresh_id_recorded_first() {
    let server = Scripted::start();
    let (core, write) = kept(&server, item(2, "mine"), item(1, "base"));
    let first = copy_id(&core, &write);
    server.on(
        &door(),
        vec![read(1, "base", "active"), read(1, "base", "active")],
    );
    server.on(&format!("{}/versions", door()), vec![history(&[])]);
    server.on(
        "/items",
        vec![
            certified(scripted::refusal(409, "id_reused")),
            copy_written("unused"),
        ],
    );

    core.release(&write).unwrap();
    core.drain().unwrap();
    let second = copy_id(&core, &write);
    assert_ne!(second, first);
    core.drain().unwrap();

    let posts = sent(&server, "POST", "/items");
    assert_eq!(posts.len(), 2, "{:?}", server.paths());
    assert_eq!(posts[0].1["id"], first);
    assert_eq!(posts[1].1["id"], second);
    assert_ne!(posts[0].2, posts[1].2);
}

#[test]
fn an_edit_refused_for_what_the_server_holds_stays_blocked_and_goes_as_a_copy_under_a_fresh_key() {
    let server = Scripted::start();
    let (core, write) = kept(&server, item(2, "mine"), item(1, "base"));
    answered_edit(&core, "w1", 2, "mine", proven(1, "base"));
    server.on(
        &door(),
        vec![
            read(1, "base", "active"),
            certified(scripted::refusal(400, "invalid_properties")),
            read(1, "base", "active"),
            read(1, "base", "active"),
        ],
    );
    server.on(&format!("{}/versions", door()), vec![history(&[])]);
    server.on("/items", vec![copy_written(&copy_id(&core, &write))]);

    core.release(&write).unwrap();
    core.drain().unwrap();
    assert_eq!(
        verdict(&core, &write),
        (Some(Verdict::Blocked), Some("server_restored".into()))
    );
    core.release(&write).unwrap();
    core.drain().unwrap();

    let patches = sent(&server, "PATCH", &door());
    let posts = sent(&server, "POST", "/items");
    assert_eq!(patches.len(), 1);
    assert_eq!(posts.len(), 1, "{:?}", server.paths());
    assert_ne!(posts[0].2, patches[0].2);
}

const OTHER: &str = "01a1f3ff-ea0f-7520-83bc-0e845f473eee";
const EDGE: &str = "01a1f3ff-ea0f-7520-83bc-0e845f473eef";

fn edge_door() -> String {
    format!("/edges/{EDGE}")
}

fn edge_wire(version: i64, note: &str) -> Value {
    json!({
        "id": EDGE, "from_id": ITEM, "to_id": OTHER, "edge_type": "references",
        "properties": { "note": note }, "version": version,
        "created_at": AT, "updated_at": AT, "last_activity_at": AT,
    })
}

fn edge(version: i64, note: &str) -> crate::model::Edge {
    let wire: crate::wire::WireEdge = serde_json::from_value(edge_wire(version, note)).unwrap();
    crate::model::Edge {
        id: wire.id,
        from_id: wire.from_id,
        to_id: wire.to_id,
        edge_type: wire.edge_type,
        properties: wire.properties,
        version: wire.version,
        created_at: wire.created_at,
        updated_at: wire.updated_at,
    }
}

fn edge_print(version: i64, note: &str) -> String {
    edge(version, note).fingerprint()
}

/// A copy that held the edge with `held` where the server, when compared, held it with `at_compare`: one recovery edit, blocked `server_restored`.
fn kept_edge(server: &Scripted, held: &str, at_compare: &str) -> (Arc<Core>, String) {
    let core = copy(server);
    holding_a_catalog(&core);
    {
        let conn = core.conn().unwrap();
        let catalog = crate::catalog::load(&conn).unwrap();
        for (id, title) in [(ITEM, "from"), (OTHER, "to")] {
            let mut ends = wire(1, title, "active");
            ends["id"] = id.into();
            store::put_server_item(
                &conn,
                &serde_json::from_value(ends).unwrap(),
                Some(&[]),
                &catalog,
            )
            .unwrap();
        }
        store::put_server_edge(&conn, &edge(2, held).as_wire()).unwrap();
        crate::restored::keep(
            &conn,
            &catalog,
            Some(crate::restored::Lost::updating_edge(
                edge(2, held),
                edge(1, at_compare),
            )),
        )
        .unwrap();
    }
    let queue = core.queue().unwrap();
    assert_eq!(queue.len(), 1, "{queue:?}");
    assert_eq!(queue[0].kind, WriteKind::UpdateEdge);
    assert_eq!(
        queue[0].blocked_reason(),
        Some(BlockedReason::ServerRestored)
    );
    let id = queue[0].id.clone();
    (core, id)
}

fn edge_written(status: u16, version: i64, note: &str) -> Answer {
    certified(scripted::json(
        status,
        &json!({ "edge": edge_wire(version, note) }).to_string(),
    ))
}

#[test]
fn an_edge_update_answered_gone_stays_blocked_and_goes_as_a_create_of_the_edge_on_release() {
    let server = Scripted::start();
    let (core, write) = kept_edge(&server, "mine", "base");
    server.on(
        &edge_door(),
        vec![
            certified(scripted::refusal(404, "edge_not_found")),
            edge_written(200, 1, "mine"),
        ],
    );
    server.on("/edges", vec![edge_written(201, 1, "mine")]);

    assert!(core.release(&write).unwrap());
    core.drain().unwrap();
    assert_eq!(
        verdict(&core, &write),
        (Some(Verdict::Blocked), Some("server_restored".into())),
        "the person's edge is kept, not dropped"
    );
    assert!(sent(&server, "POST", "/edges").is_empty());
    assert!(core.release(&write).unwrap());
    core.drain().unwrap();

    let patches = sent(&server, "PATCH", &edge_door());
    assert_eq!(patches.len(), 1, "{:?}", server.paths());
    assert_eq!(patches[0].1["fingerprint"], edge_print(1, "base"));
    let posts = sent(&server, "POST", "/edges");
    assert_eq!(posts.len(), 1, "{:?}", server.paths());
    let (_, body, key) = &posts[0];
    assert_eq!(body["id"], EDGE);
    assert_eq!(body["from_id"], ITEM);
    assert_eq!(body["to_id"], OTHER);
    assert_eq!(body["edge_type"], "references");
    assert_eq!(body["properties"]["note"], "mine");
    assert_ne!(key, &patches[0].2, "the create goes under a fresh key");
    assert_eq!(verdict(&core, &write).0, Some(Verdict::Accepted));
}

#[test]
fn an_edge_made_again_where_another_edge_holds_its_place_or_id_stays_blocked() {
    for (status, code) in [(409, "id_reused"), (400, "edge_constraint_violation")] {
        let server = Scripted::start();
        let (core, write) = kept_edge(&server, "mine", "base");
        server.on(
            &edge_door(),
            vec![certified(scripted::refusal(404, "edge_not_found"))],
        );
        server.on("/edges", vec![certified(scripted::refusal(status, code))]);

        core.release(&write).unwrap();
        core.drain().unwrap();
        core.release(&write).unwrap();
        core.drain().unwrap();

        assert_eq!(sent(&server, "POST", "/edges").len(), 1, "{code}");
        assert_eq!(
            verdict(&core, &write),
            (Some(Verdict::Blocked), Some("server_restored".into())),
            "{code}"
        );
        assert_eq!(
            core.get_edge(EDGE).unwrap().unwrap().properties["note"],
            "mine",
            "{code}: the person's edge stays in the copy"
        );
    }
}

#[test]
fn an_edge_another_writer_changed_records_its_base_and_is_left_out_of_a_release_of_every_write() {
    let server = Scripted::start();
    let (core, write) = kept_edge(&server, "mine", "base");
    let conflict = certified(scripted::json(
        409,
        &json!({ "error": { "code": "version_conflict", "message": "scripted" },
                 "current": edge_wire(3, "theirs") })
        .to_string(),
    ));
    server.on(&edge_door(), vec![conflict, edge_written(200, 4, "mine")]);

    core.release(&write).unwrap();
    core.drain().unwrap();
    assert_eq!(
        verdict(&core, &write),
        (Some(Verdict::Blocked), Some("server_restored".into()))
    );
    assert_eq!(
        core.release_reason(BlockedReason::ServerRestored).unwrap(),
        0,
        "a release of every blocked write sends nothing over another writer's change"
    );
    core.drain().unwrap();
    assert_eq!(sent(&server, "PATCH", &edge_door()).len(), 1);

    core.release(&write).unwrap();
    core.drain().unwrap();
    let patches = sent(&server, "PATCH", &edge_door());
    assert_eq!(patches.len(), 2, "{:?}", server.paths());
    assert_eq!(patches[1].1["version"], 3);
    assert_eq!(patches[1].1["fingerprint"], edge_print(3, "theirs"));
    assert_eq!(verdict(&core, &write).0, Some(Verdict::Accepted));
}

#[test]
fn a_removal_another_writer_changed_the_item_under_is_left_out_of_a_release_of_every_write() {
    let server = Scripted::start();
    let core = copy(&server);
    holding_a_catalog(&core);
    {
        let conn = core.conn().unwrap();
        let catalog = crate::catalog::load(&conn).unwrap();
        store::put_server_item(&conn, &item(1, "base").as_wire(), Some(&[]), &catalog).unwrap();
        crate::restored::keep(
            &conn,
            &catalog,
            Some(crate::restored::Lost::removing(item(1, "base"))),
        )
        .unwrap();
    }
    let queue = core.queue().unwrap();
    assert_eq!(queue.len(), 1, "{queue:?}");
    let write = queue[0].id.clone();
    let door = match queue[0].kind {
        WriteKind::TrashNamedItem => "/items/trash-named".to_string(),
        WriteKind::TransitionItem => format!("{}/transition", door()),
        other => panic!("a removal is kept as {other:?}"),
    };
    let conflict = certified(scripted::json(
        409,
        &json!({ "error": { "code": "version_conflict", "message": "scripted" },
                 "current": wire(3, "theirs", "active") })
        .to_string(),
    ));
    server.on(&door, vec![conflict, read(4, "theirs", "trashed")]);

    core.release(&write).unwrap();
    core.drain().unwrap();
    assert_eq!(
        verdict(&core, &write),
        (Some(Verdict::Blocked), Some("server_restored".into()))
    );
    assert_eq!(
        core.release_reason(BlockedReason::ServerRestored).unwrap(),
        0,
        "a release of every blocked write sends nothing over another writer's change"
    );
    core.drain().unwrap();
    assert_eq!(sent(&server, "POST", &door).len(), 1);

    core.release(&write).unwrap();
    let _ = core.drain();
    let posts = sent(&server, "POST", &door);
    assert_eq!(posts.len(), 2, "{:?}", server.paths());
    let (query, body, key) = &posts[1];
    let named = format!("{} {body}", query.replace("%3A", ":"));
    assert!(
        named.contains(&print("theirs")),
        "the release names the base the answer gave: {named}"
    );
    assert!(
        !named.contains(&print("base")),
        "and not the old one: {named}"
    );
    assert_ne!(key, &posts[0].2);
}

const FOUND: &str = "01a1f3ff-ea0f-7520-83bc-0e845f473ef0";

fn exists(id: &str) -> Answer {
    certified(scripted::json(
        409,
        &json!({ "error": { "code": "item_exists", "message": "scripted",
                            "details": { "existing_id": id, "matched_by": "source_id" } } })
        .to_string(),
    ))
}

fn read_found(version: i64, title: &str, state: &str) -> Answer {
    let mut found = wire(version, title, state);
    found["id"] = FOUND.into();
    certified(scripted::json(
        200,
        &json!({ "item": found, "metadata": { "tags": [] }, "listed": true }).to_string(),
    ))
}

#[test]
fn a_recreate_refused_for_an_item_that_holds_its_id_or_key_stays_blocked() {
    for (refusal, code) in [
        (exists(FOUND), "item_exists"),
        (certified(scripted::refusal(409, "id_reused")), "id_reused"),
        (
            certified(scripted::refusal(403, "type_not_permitted")),
            "type_not_permitted",
        ),
    ] {
        let server = Scripted::start();
        let (core, write) = kept(&server, item(2, "mine"), item(1, "base"));
        server.on(
            &door(),
            vec![certified(scripted::refusal(404, "item_not_found"))],
        );
        server.on("/items", vec![refusal]);

        core.release(&write).unwrap();
        core.drain().unwrap();

        let posts = sent(&server, "POST", "/items");
        assert_eq!(posts.len(), 1, "{code}: {:?}", server.paths());
        assert_eq!(posts[0].1["mode"], "create_only", "{code}");
        assert_eq!(
            verdict(&core, &write),
            (Some(Verdict::Blocked), Some("server_restored".into())),
            "{code}: the person's work is neither dropped nor laid on that item"
        );
        assert_eq!(
            core.get(ITEM).unwrap().unwrap().properties["title"],
            "mine",
            "{code}"
        );
    }
}

#[test]
fn a_recreate_refused_id_reused_is_tried_again_and_stays_blocked_while_no_item_can_be_read() {
    let server = Scripted::start();
    let (core, write) = kept(&server, item(2, "mine"), item(1, "base"));
    server.on(
        &door(),
        vec![certified(scripted::refusal(404, "item_not_found"))],
    );
    server.on(
        "/items",
        vec![certified(scripted::refusal(409, "id_reused"))],
    );

    core.release(&write).unwrap();
    core.drain().unwrap();
    core.release(&write).unwrap();
    core.drain().unwrap();

    let posts = sent(&server, "POST", "/items");
    assert_eq!(posts.len(), 2, "{:?}", server.paths());
    assert!(posts.iter().all(|post| post.1["id"] == ITEM
        && post.1["mode"] == "create_only"
        && post.1.get("conflicted_copy_of").is_none()));
    assert_ne!(posts[0].2, posts[1].2, "the second goes under a fresh key");
    assert_eq!(
        verdict(&core, &write),
        (Some(Verdict::Blocked), Some("server_restored".into()))
    );
}

#[test]
fn a_release_after_item_exists_compares_the_item_it_named_and_keeps_a_copy_beside_it() {
    let server = Scripted::start();
    let (core, write) = kept(&server, item(2, "mine"), item(1, "base"));
    server.on(
        &door(),
        vec![certified(scripted::refusal(404, "item_not_found"))],
    );
    server.on(
        &format!("/items/{FOUND}"),
        vec![read_found(5, "theirs", "active")],
    );
    let copy = copy_id(&core, &write);
    server.on("/items", vec![exists(FOUND), copy_written(&copy)]);

    core.release(&write).unwrap();
    core.drain().unwrap();
    core.release(&write).unwrap();
    core.drain().unwrap();

    let posts = sent(&server, "POST", "/items");
    assert_eq!(posts.len(), 2, "{:?}", server.paths());
    assert_eq!(posts[1].1["conflicted_copy_of"], FOUND);
    assert_eq!(posts[1].1["id"], copy);
    assert_eq!(posts[1].1["properties"]["title"], "mine");
    assert!(sent(&server, "PATCH", &format!("/items/{FOUND}")).is_empty());
    assert_eq!(verdict(&core, &write).0, Some(Verdict::Conflicted));
    assert_eq!(
        core.get(FOUND).unwrap().unwrap().properties["title"],
        "theirs"
    );
    assert!(
        core.get(ITEM).unwrap().is_none(),
        "the restored server holds nothing at the copy's own ID"
    );
}

#[test]
fn a_release_after_item_exists_withdraws_the_work_where_the_item_named_holds_its_content() {
    let server = Scripted::start();
    let (core, write) = kept(&server, item(2, "mine"), item(1, "base"));
    server.on(
        &door(),
        vec![certified(scripted::refusal(404, "item_not_found"))],
    );
    server.on(
        &format!("/items/{FOUND}"),
        vec![read_found(5, "mine", "active")],
    );
    server.on("/items", vec![exists(FOUND)]);

    core.release(&write).unwrap();
    core.drain().unwrap();
    core.release(&write).unwrap();
    core.drain().unwrap();

    assert_eq!(sent(&server, "POST", "/items").len(), 1);
    assert_eq!(verdict(&core, &write).0, Some(Verdict::Accepted));
    assert_eq!(core.get(FOUND).unwrap().unwrap().version, 5);
    assert!(core.get(ITEM).unwrap().is_none());
}

fn in_a_folder(core: &Core) {
    store::meta_set(
        &core.conn().unwrap(),
        crate::folder::settings_file::META_FOLDER,
        "folder",
    )
    .unwrap();
}

#[test]
fn a_folder_s_store_keeps_blocked_what_a_release_would_put_beside_its_file_as_an_unbound_copy() {
    let server = Scripted::start();
    let (core, write) = kept(&server, item(2, "mine"), item(1, "base"));
    in_a_folder(&core);
    server.on(
        &door(),
        vec![read(1, "base", "active"), read(1, "base", "active")],
    );
    server.on(&format!("{}/versions", door()), vec![history(&[])]);
    server.on("/items", vec![copy_written(&copy_id(&core, &write))]);

    core.release(&write).unwrap();
    let report = core.drain().unwrap();

    assert!(
        sent(&server, "POST", "/items").is_empty(),
        "a copy no file is bound to was asked for: {:?}",
        server.paths()
    );
    assert_eq!(
        verdict(&core, &write),
        (Some(Verdict::Blocked), Some("server_restored".into()))
    );
    assert_eq!(core.get(ITEM).unwrap().unwrap().properties["title"], "mine");
    assert!(report.held + report.answered > 0, "{report:?}");
}

#[test]
fn a_folder_s_recovery_edit_the_item_changed_under_stays_blocked_rather_than_copied() {
    let server = Scripted::start();
    let (core, write) = kept(&server, item(2, "mine"), item(1, "base"));
    in_a_folder(&core);
    answered_edit(&core, "w1", 2, "mine", proven(1, "base"));
    server.on(
        &door(),
        vec![
            read(1, "base", "active"),
            certified(scripted::refusal(409, "ancestor_unavailable")),
            read(2, "theirs", "active"),
        ],
    );
    server.on(&format!("{}/versions", door()), vec![history(&[])]);

    core.release(&write).unwrap();
    core.drain().unwrap();
    core.drain().unwrap();

    assert_eq!(sent(&server, "PATCH", &door()).len(), 1);
    assert!(
        sent(&server, "POST", "/items").is_empty(),
        "{:?}",
        server.paths()
    );
    assert_eq!(
        verdict(&core, &write),
        (Some(Verdict::Blocked), Some("server_restored".into()))
    );
}

#[test]
fn a_folder_s_edit_released_from_ancestor_unavailable_gets_no_recovery_row() {
    let server = Scripted::start();
    let core = copy(&server);
    holding_a_catalog(&core);
    in_a_folder(&core);
    {
        let conn = core.conn().unwrap();
        let catalog = crate::catalog::load(&conn).unwrap();
        store::put_server_item(&conn, &item(1, "base").as_wire(), Some(&[]), &catalog).unwrap();
    }
    let queued = core
        .update_item(
            ITEM,
            &crate::Edit {
                properties: json!({ "title": "mine" }).as_object().unwrap().clone(),
                base_version: Some(1),
                ..crate::Edit::default()
            },
        )
        .unwrap();
    server.on(
        &door(),
        vec![certified(scripted::refusal(409, "ancestor_unavailable"))],
    );
    core.drain().unwrap();
    assert_eq!(
        verdict(&core, &queued.id),
        (Some(Verdict::Blocked), Some("ancestor_unavailable".into()))
    );

    core.release(&queued.id).unwrap();

    assert!(
        store::restored::recovery(&core.conn().unwrap(), &queued.id)
            .unwrap()
            .is_none(),
        "the folder's own rules decide its file's write, not a copy the core makes"
    );
}

#[test]
fn a_rebased_recovery_write_is_told_in_the_drain_s_report_as_blocked() {
    let server = Scripted::start();
    let (core, write) = kept_edge(&server, "mine", "base");
    let conflict = certified(scripted::json(
        409,
        &json!({ "error": { "code": "version_conflict", "message": "scripted" },
                 "current": edge_wire(3, "theirs") })
        .to_string(),
    ));
    server.on(&edge_door(), vec![conflict]);

    core.release(&write).unwrap();
    let report = core.drain().unwrap();

    let told: Vec<_> = report
        .verdicts
        .iter()
        .filter(|told| told.id == write)
        .map(|told| (told.verdict, told.reason.clone()))
        .collect();
    assert_eq!(
        told,
        [(Some(Verdict::Blocked), Some("server_restored".to_string()))],
        "{report:?}"
    );
}

#[test]
fn an_edit_released_from_ancestor_unavailable_asks_for_a_copy_and_sends_it_again_unchanged() {
    let server = Scripted::start();
    let core = copy(&server);
    holding_a_catalog(&core);
    {
        let conn = core.conn().unwrap();
        let catalog = crate::catalog::load(&conn).unwrap();
        store::put_server_item(&conn, &item(1, "base").as_wire(), Some(&[]), &catalog).unwrap();
    }
    let queued = core
        .update_item(
            ITEM,
            &crate::Edit {
                properties: json!({ "title": "mine" }).as_object().unwrap().clone(),
                base_version: Some(1),
                ..crate::Edit::default()
            },
        )
        .unwrap();
    server.on(
        &door(),
        vec![
            certified(scripted::refusal(409, "ancestor_unavailable")),
            // The server holds other text at the base the edit named.
            read(1, "other", "active"),
        ],
    );
    core.drain().unwrap();
    let copy_id = {
        core.release(&queued.id).unwrap();
        copy_id(&core, &queued.id)
    };
    server.on(
        "/items",
        vec![
            certified(scripted::refusal(503, "unavailable")),
            copy_written(&copy_id),
        ],
    );
    let _ = core.drain();
    core.drain().unwrap();

    let posts = sent(&server, "POST", "/items");
    assert_eq!(posts.len(), 2, "{:?}", server.paths());
    for (_, body, _) in &posts {
        assert_eq!(body["conflicted_copy_of"], ITEM, "{body}");
        assert_eq!(body["id"], copy_id);
        assert_eq!(body["properties"]["title"], "mine");
        assert!(body.get("version").is_none(), "{body}");
    }
    assert_eq!(
        posts[0].1, posts[1].1,
        "an unanswered copy request went again changed"
    );
    assert_eq!(posts[0].2, posts[1].2);
    assert_eq!(verdict(&core, &queued.id).0, Some(Verdict::Conflicted));
}

#[test]
fn a_kept_create_names_create_only_and_keeps_a_copy_beside_an_item_another_writer_made_at_its_id() {
    let server = Scripted::start();
    let core = copy(&server);
    holding_a_catalog(&core);
    {
        let conn = core.conn().unwrap();
        let catalog = crate::catalog::load(&conn).unwrap();
        store::put_server_item(&conn, &item(1, "mine").as_wire(), Some(&[]), &catalog).unwrap();
        crate::restored::keep(
            &conn,
            &catalog,
            Some(crate::restored::Lost::creating(vec![item(1, "mine")])),
        )
        .unwrap();
    }
    let write = core.queue().unwrap()[0].id.clone();
    let copy = copy_id(&core, &write);
    server.on(&door(), vec![read(1, "theirs", "active")]);
    server.on(
        "/items",
        vec![
            certified(scripted::json(
                409,
                &json!({ "error": { "code": "item_exists", "message": "scripted",
                                    "details": { "existing_id": ITEM, "matched_by": "id" } } })
                .to_string(),
            )),
            copy_written(&copy),
        ],
    );

    core.release(&write).unwrap();
    core.drain().unwrap();
    assert_eq!(
        verdict(&core, &write),
        (Some(Verdict::Blocked), Some("server_restored".into())),
        "the person's item was taken as the one another writer made"
    );
    core.release(&write).unwrap();
    core.drain().unwrap();

    let posts = sent(&server, "POST", "/items");
    assert_eq!(posts.len(), 2, "{:?}", server.paths());
    assert_eq!(posts[0].1["mode"], "create_only");
    assert_eq!(posts[0].1["id"], ITEM);
    assert_eq!(posts[1].1["conflicted_copy_of"], ITEM);
    assert_eq!(posts[1].1["properties"]["title"], "mine");
    assert_eq!(verdict(&core, &write).0, Some(Verdict::Conflicted));
}

#[test]
fn an_event_at_this_device_s_unconfirmed_version_with_other_text_takes_the_row_only_once_it_is_set_aside()
 {
    for (seen, read_only) in [(false, false), (true, false), (false, true), (true, true)] {
        let server = Scripted::start();
        let core = copy(&server);
        holding_a_catalog(&core);
        let conn = core.conn().unwrap();
        let catalog = crate::catalog::load(&conn).unwrap();
        let mut mine = item(2, "mine").as_wire();
        mine.read_only = read_only;
        store::put_server_item(&conn, &mine, Some(&[]), &catalog).unwrap();
        drop(conn);
        answered_edit(&core, "w1", 2, "mine", proven(1, "base"));
        let conn = core.conn().unwrap();
        conn.execute("UPDATE answer_receipts SET seen = ?1", [seen])
            .unwrap();
        let event: crate::wire::EventPayload = serde_json::from_value(json!({
            "event_type": "item.updated",
            "item": wire(2, "theirs", "active"),
        }))
        .unwrap();

        store::restored::hold_before_taking(&conn, &event).unwrap();

        let (items, _) = store::restored::held_back(&conn).unwrap();
        let held: Vec<_> = items
            .iter()
            .map(|item| item.properties["title"].clone())
            .collect();
        if seen {
            assert!(held.is_empty(), "a confirmed write was set aside: {held:?}");
        } else {
            assert_eq!(
                held,
                ["mine"],
                "the person's text was not set aside (read only: {read_only})"
            );
        }
    }
}

#[test]
fn an_edge_this_device_made_and_then_changed_is_judged_held_by_its_later_answer_alone() {
    for later in [true, false] {
        let server = Scripted::start();
        let core = copy(&server);
        let receipt = |write: &str, version: i64, note: &str, kind: &str| {
            core.conn()
                .unwrap()
                .execute(
                    "INSERT INTO answer_receipts
                       (write_id, subject, id, version, updated_at, removal, answered_at, seen,
                        fingerprint, kind, base)
                     VALUES (?1, 'edge', ?2, ?3, ?4, 0, ?5, 0, ?6, ?7, 'absent')",
                    rusqlite::params![
                        write,
                        EDGE,
                        version,
                        AT,
                        store::now_millis() + version,
                        edge_print(version, note),
                        kind
                    ],
                )
                .unwrap();
        };
        receipt("made", 1, "made", "create_edge");
        if later {
            receipt("changed", 2, "changed", "update_edge");
        }
        server.on(
            &edge_door(),
            vec![certified(scripted::json(
                200,
                &json!({ "edge": edge_wire(2, "changed") }).to_string(),
            ))],
        );
        server.on(
            "/events",
            vec![scripted::stream(
                vec![
                    scripted::copy_marker("stream_cursor", "10"),
                    scripted::copy_marker("stream_live", "10"),
                ],
                scripted::Then::End,
            )],
        );
        let caught = core.catch_up();
        if later {
            assert!(caught.is_ok(), "{caught:?} {:?}", server.paths());
        } else {
            // The witness: the same read, with no later answer of this device, takes the create as lost.
            assert!(
                matches!(caught, Err(crate::CoreError::CopyExpired { .. })),
                "{caught:?}"
            );
        }
    }
}

fn in_state(version: i64, title: &str, state: &str, tags: &[&str]) -> Item {
    Item::from_wire(
        serde_json::from_value(wire(version, title, state)).unwrap(),
        tags.iter().map(|tag| (*tag).to_string()).collect(),
    )
    .unwrap()
}

/// A copy that held the item in `held_state`, with `tags`, by this device's own answered change of state, where the server, when compared, held it in `server_state` with no tags.
fn kept_state(server: &Scripted, held_state: &str, server_state: &str, tags: &[&str]) -> Arc<Core> {
    kept_moved(server, (1, "base"), held_state, server_state, tags)
}

/// `kept_state`, where the copy held `held` (version, title) and the server, when compared, version 1 titled "base".
fn kept_moved(
    server: &Scripted,
    held: (i64, &str),
    held_state: &str,
    server_state: &str,
    tags: &[&str],
) -> Arc<Core> {
    let core = copy(server);
    holding_a_catalog(&core);
    {
        let conn = core.conn().unwrap();
        let (kind, body) = match held_state {
            "active" => ("restore_item", "{}".to_string()),
            state => ("transition_item", json!({ "state": state }).to_string()),
        };
        conn.execute(
            "INSERT INTO answer_receipts
               (write_id, subject, id, version, updated_at, removal, answered_at, seen, kind, body, base)
             VALUES ('moved', 'item', ?1, 1, '2026-01-02T00:00:00Z', 0, ?2, 1, ?3, ?4, 'unproven')",
            rusqlite::params![ITEM, store::now_millis(), kind, body],
        )
        .unwrap();
        let catalog = crate::catalog::load(&conn).unwrap();
        let at_compare = in_state(1, "base", server_state, &[]);
        store::put_server_item(&conn, &at_compare.as_wire(), Some(&[]), &catalog).unwrap();
        crate::restored::keep(
            &conn,
            &catalog,
            Some(crate::restored::Lost::updating(
                in_state(held.0, held.1, held_state, tags),
                at_compare,
            )),
        )
        .unwrap();
    }
    core
}

fn kept_archived(server: &Scripted, server_state: &str) -> Arc<Core> {
    kept_state(server, "archived", server_state, &[])
}

fn kinds(core: &Core) -> Vec<WriteKind> {
    core.queue()
        .unwrap()
        .iter()
        .map(|write| write.kind)
        .collect()
}

fn moves(server: &Scripted) -> Vec<String> {
    server
        .paths()
        .into_iter()
        .filter(|path| {
            path.ends_with("/restore") || path.ends_with("/transition") || path.ends_with("/tags")
        })
        .collect()
}

fn moved(version: i64, state: &str) -> Answer {
    certified(scripted::json(
        200,
        &json!({ "item": wire(version, "base", state) }).to_string(),
    ))
}

#[test]
fn an_item_held_archived_that_the_server_holds_in_the_bin_goes_back_as_a_restore_then_an_archive() {
    let server = Scripted::start();
    let core = kept_archived(&server, "trashed");
    let queue = core.queue().unwrap();
    let kinds: Vec<_> = queue.iter().map(|write| write.kind).collect();
    assert_eq!(
        kinds,
        [WriteKind::RestoreItem, WriteKind::TransitionItem],
        "{queue:?}"
    );
    let (restore, archive) = (&queue[0], &queue[1]);
    assert_eq!(archive.body["state"], "archived");
    assert_eq!(archive.body["from"], "active");
    assert_eq!(archive.depends_on, std::slice::from_ref(&restore.id));
    for write in &queue {
        assert_eq!(write.base_version, Some(1));
        assert_eq!(write.blocked_reason(), Some(BlockedReason::ServerRestored));
    }
    server.on(&format!("{}/restore", door()), vec![moved(1, "active")]);
    server.on(
        &format!("{}/transition", door()),
        vec![moved(1, "archived")],
    );
    server.on(
        &door(),
        vec![read(1, "base", "active"), read(1, "base", "archived")],
    );

    assert_eq!(
        core.release_reason(BlockedReason::ServerRestored).unwrap(),
        2
    );
    let drained = core.drain();
    assert!(drained.is_ok(), "{drained:?} {:?}", server.paths());

    let order: Vec<_> = server
        .paths()
        .into_iter()
        .filter(|path| path.ends_with("/restore") || path.ends_with("/transition"))
        .collect();
    assert_eq!(
        order,
        [
            format!("{}/restore", door()),
            format!("{}/transition", door())
        ]
    );
    let transitions = sent(&server, "POST", &format!("{}/transition", door()));
    assert_eq!(transitions[0].1["state"], "archived");
    assert_eq!(transitions[0].1["from"], "active");
    assert_eq!(verdict(&core, &restore.id).0, Some(Verdict::Accepted));
    assert_eq!(verdict(&core, &archive.id).0, Some(Verdict::Accepted));
}

#[test]
fn an_archive_kept_behind_a_restore_is_not_sent_while_the_restore_is_blocked_or_refused() {
    let server = Scripted::start();
    let core = kept_archived(&server, "trashed");
    let queue = core.queue().unwrap();
    assert_eq!(queue.len(), 2, "{queue:?}");
    let (restore, archive) = (queue[0].id.clone(), queue[1].id.clone());
    let changed_in_the_bin = json!({
        "error": { "code": "version_conflict", "message": "scripted" },
        "current": wire(2, "theirs", "trashed"),
    });
    server.on(
        &format!("{}/restore", door()),
        vec![
            certified(scripted::json(409, &changed_in_the_bin.to_string())),
            certified(scripted::refusal(422, "validation_failed")),
        ],
    );
    server.on(&door(), vec![read(2, "theirs", "trashed")]);

    core.release_reason(BlockedReason::ServerRestored).unwrap();
    core.drain().unwrap();
    assert_eq!(verdict(&core, &restore).0, Some(Verdict::Blocked));
    assert_eq!(verdict(&core, &archive).0, Some(Verdict::Blocked));

    core.release(&restore).unwrap();
    let _ = core.drain();
    assert_eq!(verdict(&core, &restore).0, Some(Verdict::Refused));
    assert_eq!(verdict(&core, &archive).0, Some(Verdict::Refused));
    assert!(
        sent(&server, "POST", &format!("{}/transition", door())).is_empty(),
        "{:?}",
        server.paths()
    );
}

#[test]
fn an_item_held_archived_that_the_server_holds_active_goes_back_as_one_archive() {
    let server = Scripted::start();
    let core = kept_archived(&server, "active");
    let queue = core.queue().unwrap();
    assert_eq!(queue.len(), 1, "{queue:?}");
    assert_eq!(queue[0].kind, WriteKind::TransitionItem);
    assert_eq!(queue[0].body["from"], "active");
    assert!(queue[0].depends_on.is_empty());
}

#[test]
fn an_archive_goes_on_where_another_client_restored_the_item_before_the_restore_behind_it() {
    let server = Scripted::start();
    let core = kept_archived(&server, "trashed");
    let queue = core.queue().unwrap();
    let (restore, archive) = (queue[0].id.clone(), queue[1].id.clone());
    server.on(
        &format!("{}/restore", door()),
        vec![certified(scripted::refusal(400, "invalid_transition"))],
    );
    server.on(
        &format!("{}/transition", door()),
        vec![moved(1, "archived")],
    );
    server.on(
        &door(),
        vec![read(1, "base", "active"), read(1, "base", "archived")],
    );

    core.release_reason(BlockedReason::ServerRestored).unwrap();
    let drained = core.drain();
    assert!(drained.is_ok(), "{drained:?} {:?}", server.paths());

    assert_eq!(
        moves(&server),
        [
            format!("{}/restore", door()),
            format!("{}/transition", door())
        ]
    );
    let transitions = sent(&server, "POST", &format!("{}/transition", door()));
    assert_eq!(transitions[0].1["from"], "active");
    assert!(
        store::queued_write(&core.conn().unwrap(), &restore)
            .unwrap()
            .is_none(),
        "the restore whose goal another client met stayed queued"
    );
    assert_eq!(verdict(&core, &archive).0, Some(Verdict::Accepted));
    let held = store::item_by_id(&core.conn().unwrap(), ITEM)
        .unwrap()
        .unwrap();
    assert_eq!(held.state, crate::model::ItemState::Archived);
}

#[test]
fn an_archive_behind_a_restore_another_client_beat_and_then_archived_is_kept_on_the_state_it_found()
{
    let server = Scripted::start();
    let core = kept_archived(&server, "trashed");
    let queue = core.queue().unwrap();
    let (restore, archive) = (queue[0].id.clone(), queue[1].id.clone());
    server.on(
        &format!("{}/restore", door()),
        vec![certified(scripted::refusal(400, "invalid_transition"))],
    );
    server.on(
        &format!("{}/transition", door()),
        vec![certified(scripted::refusal(409, "state_conflict"))],
    );
    server.on(&door(), vec![read(1, "base", "archived")]);

    core.release_reason(BlockedReason::ServerRestored).unwrap();
    core.drain().unwrap();

    assert!(
        store::queued_write(&core.conn().unwrap(), &restore)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        verdict(&core, &archive),
        (
            Some(Verdict::Blocked),
            Some(BlockedReason::ServerRestored.as_str().to_string())
        )
    );
    let held = store::queued_write(&core.conn().unwrap(), &archive)
        .unwrap()
        .unwrap();
    assert_eq!(held.body["from"], "archived");
    assert!(held.depends_on.is_empty());
}

#[test]
fn a_lone_restore_another_client_beat_is_taken_out_and_nothing_is_sent_again() {
    let server = Scripted::start();
    let core = kept_state(&server, "active", "trashed", &[]);
    assert_eq!(kinds(&core), [WriteKind::RestoreItem]);
    server.on(
        &format!("{}/restore", door()),
        vec![certified(scripted::refusal(400, "invalid_transition"))],
    );
    server.on(&door(), vec![read(1, "base", "active")]);

    core.release_reason(BlockedReason::ServerRestored).unwrap();
    core.drain().unwrap();
    assert!(core.queue().unwrap().is_empty(), "{:?}", core.queue());
    core.drain().unwrap();
    assert_eq!(
        sent(&server, "POST", &format!("{}/restore", door())).len(),
        1,
        "{:?}",
        server.paths()
    );
    let held = store::item_by_id(&core.conn().unwrap(), ITEM)
        .unwrap()
        .unwrap();
    assert_eq!(held.state, crate::model::ItemState::Active);
}

#[test]
fn a_kept_tag_of_an_item_the_server_holds_in_the_bin_waits_for_the_restore() {
    for (held, expected) in [
        (
            "archived",
            vec![
                WriteKind::RestoreItem,
                WriteKind::AddTag,
                WriteKind::TransitionItem,
            ],
        ),
        ("active", vec![WriteKind::RestoreItem, WriteKind::AddTag]),
    ] {
        let server = Scripted::start();
        let core = kept_state(&server, held, "trashed", &["kept"]);
        let queue = core.queue().unwrap();
        assert_eq!(kinds(&core), expected, "{queue:?}");
        assert_eq!(queue[1].depends_on, std::slice::from_ref(&queue[0].id));

        server.on(&format!("{}/restore", door()), vec![moved(1, "active")]);
        server.on(
            &format!("{}/transition", door()),
            vec![moved(1, "archived")],
        );
        server.on(
            &format!("{}/tags", door()),
            vec![certified(scripted::json(200, r#"{"tags":["kept"]}"#))],
        );
        server.on(&door(), vec![read(1, "base", held)]);
        core.release_reason(BlockedReason::ServerRestored).unwrap();
        let drained = core.drain();
        assert!(drained.is_ok(), "{drained:?} {:?}", server.paths());
        assert_eq!(
            moves(&server)[..2],
            [format!("{}/restore", door()), format!("{}/tags", door())]
        );
        for write in &queue {
            assert_eq!(verdict(&core, &write.id).0, Some(Verdict::Accepted));
        }
    }
}

#[test]
fn a_kept_tag_goes_before_a_move_into_the_bin() {
    let server = Scripted::start();
    let core = kept_state(&server, "trashed", "active", &["kept"]);
    let queue = core.queue().unwrap();
    assert_eq!(
        kinds(&core),
        [WriteKind::AddTag, WriteKind::TransitionItem],
        "{queue:?}"
    );
    assert!(queue.iter().all(|write| write.depends_on.is_empty()));
}

#[test]
fn a_lone_restore_another_client_beat_and_then_archived_is_kept_as_a_move_to_active_from_the_state_found()
 {
    let server = Scripted::start();
    let core = kept_state(&server, "active", "trashed", &["kept"]);
    assert_eq!(kinds(&core), [WriteKind::RestoreItem, WriteKind::AddTag]);
    let queue = core.queue().unwrap();
    let (restore, tag) = (queue[0].id.clone(), queue[1].id.clone());
    server.on(
        &format!("{}/restore", door()),
        vec![certified(scripted::refusal(400, "invalid_transition"))],
    );
    server.on(
        &format!("{}/tags", door()),
        vec![certified(scripted::json(200, r#"{"tags":["kept"]}"#))],
    );
    server.on(&door(), vec![read(1, "base", "archived")]);

    core.release_reason(BlockedReason::ServerRestored).unwrap();
    core.drain().unwrap();

    assert_eq!(
        verdict(&core, &restore),
        (
            Some(Verdict::Blocked),
            Some(BlockedReason::ServerRestored.as_str().to_string())
        ),
        "the person's restore was dropped on an item another client archived"
    );
    let kept = store::queued_write(&core.conn().unwrap(), &restore)
        .unwrap()
        .unwrap();
    assert_eq!(kept.kind, WriteKind::TransitionItem);
    assert_eq!(kept.body["state"], "active");
    assert_eq!(kept.body["from"], "archived");
    assert_eq!(kept.base_version, Some(1));
    assert_eq!(verdict(&core, &tag).0, Some(Verdict::Accepted));

    server.on(&format!("{}/transition", door()), vec![moved(1, "active")]);
    assert!(core.release(&restore).unwrap());
    let drained = core.drain();
    assert!(drained.is_ok(), "{drained:?} {:?}", server.paths());
    let transitions = sent(&server, "POST", &format!("{}/transition", door()));
    assert_eq!(transitions.len(), 1, "{:?}", server.paths());
    assert_eq!(transitions[0].1["state"], "active");
    assert_eq!(transitions[0].1["from"], "archived");
    assert!(
        transitions[0].0.contains("version=1"),
        "{}",
        transitions[0].0
    );
    assert_eq!(
        sent(&server, "POST", &format!("{}/restore", door())).len(),
        1
    );
    assert_eq!(verdict(&core, &restore).0, Some(Verdict::Accepted));
}

#[test]
fn a_kept_edit_of_an_item_the_server_holds_in_the_bin_waits_for_the_restore() {
    for (held, expected, order) in [
        (
            "archived",
            vec![
                WriteKind::RestoreItem,
                WriteKind::TransitionItem,
                WriteKind::UpdateItem,
            ],
            vec!["restore", "transition", "PATCH"],
        ),
        (
            "active",
            vec![WriteKind::RestoreItem, WriteKind::UpdateItem],
            vec!["restore", "PATCH"],
        ),
    ] {
        let server = Scripted::start();
        let core = kept_moved(&server, (2, "mine"), held, "trashed", &[]);
        answered_edit(&core, "w1", 2, "mine", proven(1, "base"));
        let queue = core.queue().unwrap();
        assert_eq!(kinds(&core), expected, "{queue:?}");
        let (restore, edit) = (&queue[0], &queue[queue.len() - 1]);
        assert_eq!(edit.depends_on, std::slice::from_ref(&restore.id));

        server.on(&format!("{}/restore", door()), vec![moved(1, "active")]);
        server.on(
            &format!("{}/transition", door()),
            vec![moved(1, "archived")],
        );
        server.on(&format!("{}/versions", door()), vec![history(&[])]);
        // A read after each move lands, then the edit's own read before it goes.
        let mut answers = vec![read(1, "base", "active")];
        if held == "archived" {
            answers.push(read(1, "base", held));
        }
        answers.extend([
            read(1, "base", held),
            certified(scripted::json(
                200,
                &json!({ "item": wire(2, "mine", held) }).to_string(),
            )),
            read(2, "mine", held),
        ]);
        server.on(&door(), answers);
        core.release_reason(BlockedReason::ServerRestored).unwrap();
        let drained = core.drain();
        assert!(drained.is_ok(), "{drained:?} {:?}", server.paths());

        let mut doors = server.seen(&door()).into_iter();
        let sent_order: Vec<String> = server
            .paths()
            .into_iter()
            .filter_map(|path| {
                if path == door() {
                    let seen = doors.next()?;
                    (seen.method == "PATCH").then(|| "PATCH".to_string())
                } else {
                    ["restore", "transition"]
                        .into_iter()
                        .find(|end| path.ends_with(&format!("/{end}")))
                        .map(str::to_string)
                }
            })
            .collect();
        assert_eq!(sent_order, order, "{:?} {:?}", server.paths(), core.queue());
        let patches = sent(&server, "PATCH", &door());
        assert_eq!(patches[0].1["version"], 1);
        assert_eq!(patches[0].1["properties"]["title"], "mine");
        for write in &queue {
            assert_eq!(verdict(&core, &write.id).0, Some(Verdict::Accepted));
        }
    }
}
