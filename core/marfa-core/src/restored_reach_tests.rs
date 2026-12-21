use rusqlite::{Connection, params};
use serde_json::json;

use crate::model::BlockedReason;
use crate::reach::Readable;
use crate::store::{self, LogPosition, testing};
use marfa_rules::wire::WireCatalog;

const AT: &str = "2026-03-01T00:00:00.000Z";

fn edge_type(id: &str) -> serde_json::Value {
    json!({
        "id": id, "cardinality": "many-to-many", "written_from": "from",
        "from_type_constraints": ["*"], "to_type_constraints": ["*"],
        "cascade_on_delete": "orphan", "property_schema": {}, "shipped": true
    })
}

fn catalog(types: &[&str], edge_types: &[&str]) -> WireCatalog {
    WireCatalog {
        types: types
            .iter()
            .map(|id| testing::wire_type(id, None, Some("title")))
            .collect(),
        edge_types: edge_types.iter().map(|id| edge_type(id)).collect(),
    }
}

/// A copy holding a note and a bookmark, an edge of each edge type from the bookmark, and an unseen receipt for each.
fn copy() -> Connection {
    let conn = testing::conn();
    store::replace_catalog(
        &conn,
        &catalog(
            &["core.note", "core.bookmark"],
            &["references", "parent-of"],
        ),
    )
    .unwrap();
    for (id, kind) in [("n", "core.note"), ("b", "core.bookmark")] {
        let item = testing::wire_item(id, kind, "active", AT, json!({}));
        store::upsert_item(&conn, &item, None, &Default::default()).unwrap();
        unseen(&conn, "item", id, "update_item");
    }
    for (id, from, to, kind) in [
        ("e1", "n", "b", "references"),
        ("e2", "n", "b", "parent-of"),
        ("e3", "b", "n", "references"),
    ] {
        store::upsert_edge(&conn, &testing::wire_edge(id, from, to, kind)).unwrap();
        unseen(&conn, "edge", id, "create_edge");
    }
    conn
}

fn unseen(conn: &Connection, subject: &str, id: &str, kind: &str) {
    conn.execute(
        "INSERT INTO answer_receipts (write_id, subject, id, version, updated_at, removal, answered_at,
                                      seen, kind, body, base)
         VALUES (?1, ?2, ?3, 2, ?4, 0, ?5, 0, ?6, '{}', 'unproven')",
        params![format!("{kind} {id}"), subject, id, AT, store::now_millis(), kind],
    )
    .unwrap();
}

fn set_aside(conn: &Connection) -> Vec<String> {
    conn.prepare("SELECT id FROM held_back ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn a_check_under_another_reach_sets_aside_only_what_the_new_key_reads() {
    // The witness: the same copy under the reach it was built under sets every receipt's row aside.
    let conn = copy();
    store::restored::hold_unseen(&conn, None).unwrap();
    assert_eq!(set_aside(&conn), ["b", "e1", "e2", "e3", "n"]);
    assert_eq!(
        store::restored::kept_reason(&conn).unwrap(),
        BlockedReason::ServerRestored
    );

    let conn = copy();
    let key = json!({
        "type_permissions": { "core.note": "write", "core.bookmark": "none" },
        "edge_permissions": { "*": "read", "parent-of": "none" }
    });
    let reach = Readable::new(
        Some(key),
        &catalog(
            &["core.note", "core.bookmark"],
            &["references", "parent-of"],
        ),
    );
    store::restored::hold_unseen(&conn, Some(&reach)).unwrap();
    assert_eq!(
        set_aside(&conn),
        ["e1", "n"],
        "a bookmark the key no longer reads, an edge from it and an edge of a type the key no longer reads stay out"
    );
    assert_eq!(
        store::restored::kept_reason(&conn).unwrap(),
        BlockedReason::ReachChanged
    );
}

#[test]
fn a_type_the_new_catalog_lacks_is_not_set_aside_and_an_app_type_counts_as_read() {
    let conn = copy();
    let item = testing::wire_item("a", "app.thing", "active", AT, json!({}));
    store::upsert_item(&conn, &item, None, &Default::default()).unwrap();
    unseen(&conn, "item", "a", "update_item");
    let key = json!({ "type_permissions": { "core.*": "read" } });
    let reach = Readable::new(
        Some(key),
        &catalog(&["core.note", "app.thing"], &["references", "parent-of"]),
    );
    store::restored::hold_unseen(&conn, Some(&reach)).unwrap();
    assert_eq!(set_aside(&conn), ["a", "e1", "e2", "n"]);
}

#[test]
fn a_found_restore_keeps_what_it_compares_blocked_server_restored_under_any_reach() {
    let conn = copy();
    store::restored::hold_copy(&conn).unwrap();
    store::restored::hold_unseen(&conn, Some(&Readable::new(None, &catalog(&[], &[])))).unwrap();
    assert_eq!(
        store::restored::kept_reason(&conn).unwrap(),
        BlockedReason::ServerRestored
    );
}

fn followed(conn: &Connection) {
    store::meta_set(conn, store::META_INSTANCE_ID, "instance").unwrap();
    store::set_cursor(conn, "41", Some("0123456789abcdef0123456789abcdef")).unwrap();
}

#[test]
fn an_expiry_keeps_the_cursor_it_drops_for_the_next_hydration() {
    let conn = testing::conn();
    assert_eq!(
        store::log_position(&conn).unwrap(),
        None,
        "a store that never followed holds none"
    );
    followed(&conn);
    crate::reach::expire(&conn).unwrap();
    let kept = LogPosition {
        instance: "instance".into(),
        cursor: "41".into(),
        fingerprint: Some("0123456789abcdef0123456789abcdef".into()),
    };
    assert_eq!(store::log_position(&conn).unwrap().as_ref(), Some(&kept));
    assert_eq!(
        store::meta_get(&conn, store::META_EVENT_CURSOR).unwrap(),
        None
    );

    // A second expiry before any hydration finished holds no cursor, and keeps the first.
    crate::reach::expire(&conn).unwrap();
    assert_eq!(store::log_position(&conn).unwrap().as_ref(), Some(&kept));
}

#[test]
fn an_expiry_for_another_instance_keeps_no_cursor() {
    let conn = testing::conn();
    followed(&conn);
    crate::reach::expire_for_another_instance(&conn).unwrap();
    assert_eq!(store::log_position(&conn).unwrap(), None);
}
