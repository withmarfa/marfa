use rusqlite::{Connection, params};
use serde_json::json;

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

    let conn = copy();
    let reach = Readable::without(&["core.bookmark"], &["parent-of"]);
    store::restored::hold_unseen(&conn, Some(&reach)).unwrap();
    assert_eq!(
        set_aside(&conn),
        ["e1", "n"],
        "a bookmark the key no longer reads, an edge from it and an edge of a type the key no longer reads stay out"
    );
}

#[test]
fn the_types_to_ask_about_are_those_the_kept_receipts_and_a_fill_name() {
    let conn = copy();
    let (types, edge_types) = store::restored::receipt_types(&conn).unwrap();
    assert_eq!(
        types.into_iter().collect::<Vec<_>>(),
        ["core.bookmark", "core.note"]
    );
    assert_eq!(
        edge_types.into_iter().collect::<Vec<_>>(),
        ["parent-of", "references"]
    );
    conn.execute("UPDATE answer_receipts SET seen = 1", [])
        .unwrap();
    let (types, edge_types) = store::restored::receipt_types(&conn).unwrap();
    assert_eq!(
        (types.len(), edge_types.len()),
        (2, 2),
        "a write an event showed is kept 30 days"
    );
    store::fill_aside::hold(&conn, None).unwrap();
    conn.execute_batch("DELETE FROM answer_receipts; DELETE FROM edges; DELETE FROM items;")
        .unwrap();
    let (types, edge_types) = store::restored::receipt_types(&conn).unwrap();
    assert_eq!(
        (types.len(), edge_types.len()),
        (2, 2),
        "a fill cleared the rows it set aside"
    );
    store::restored::release_held_back(&conn).unwrap();
    let (types, edge_types) = store::restored::receipt_types(&conn).unwrap();
    assert!(types.is_empty() && edge_types.is_empty());
}

#[test]
fn what_a_credential_reads_is_asked_of_the_server_not_its_key() {
    use crate::scripted::*;
    let server = Scripted::start();
    let dir = tempfile::tempdir().unwrap();
    let core = crate::Core::open(
        dir.path().join("copy.sqlite"),
        Some(crate::Server {
            url: server.url(),
            key: "k".into(),
        }),
    )
    .unwrap();
    server.on_query(
        "/items",
        "type=core.bookmark",
        vec![refusal(403, "type_not_permitted")],
    );
    server.on_query(
        "/items",
        "type=core.note",
        vec![json(200, r#"{"data":[],"next_cursor":null}"#)],
    );
    server.on_query(
        "/edge-types",
        "include=counts",
        vec![json(
            200,
            r#"{"data":[{"id":"references","count":3},{"id":"parent-of"}],"next_cursor":null}"#,
        )],
    );
    let named = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
    let reach = Readable::asked(
        core.http().unwrap(),
        &catalog(&["core.note", "core.bookmark"], &[]),
        &named(&["core.bookmark", "core.note", "app.gone"]),
        &named(&["parent-of", "references"]),
    )
    .unwrap();
    assert!(reach.reads_type("core.note"));
    assert!(!reach.reads_type("core.bookmark"));
    assert!(
        !reach.reads_type("app.gone"),
        "a type the catalog lacks is not asked"
    );
    assert!(reach.reads_edge_type("references"));
    assert!(!reach.reads_edge_type("parent-of"));
    assert!(server.seen("/keys/current").is_empty());
    assert!(
        server
            .seen("/items")
            .iter()
            .all(|seen| !seen.query.contains("app.gone"))
    );
}

fn followed(conn: &Connection) {
    store::meta_set(conn, store::META_INSTANCE_ID, "instance").unwrap();
    store::set_cursor(conn, "41", Some("0123456789abcdef0123456789abcdef")).unwrap();
    store::restored::set_anchor(conn, "41", "print").unwrap();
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
        anchor: Some((41, "print".into())),
        progress: None,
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

#[test]
fn a_cursor_with_neither_fingerprint_nor_anchor_keeps_no_position() {
    let conn = testing::conn();
    followed(&conn);
    crate::reach::expire(&conn).unwrap();
    assert!(store::log_position(&conn).unwrap().is_some());
    store::set_cursor(&conn, "50", None).unwrap();
    crate::reach::expire(&conn).unwrap();
    assert_eq!(
        store::log_position(&conn).unwrap(),
        None,
        "the earlier position is behind the cursor the expiry dropped"
    );
}

#[test]
fn a_cursor_before_any_event_keeps_its_position() {
    let conn = testing::conn();
    store::meta_set(&conn, store::META_INSTANCE_ID, "instance").unwrap();
    store::set_cursor(&conn, "0", None).unwrap();
    crate::reach::expire(&conn).unwrap();
    assert_eq!(
        store::log_position(&conn).unwrap(),
        Some(LogPosition {
            instance: "instance".into(),
            cursor: "0".into(),
            fingerprint: None,
            anchor: None,
            progress: None,
        })
    );
}

#[test]
fn a_check_after_an_expiry_compares_purges_from_the_kept_position() {
    // `device/restored-purge-read` reads from the anchor the expiry dropped.
    let conn = copy();
    followed(&conn);
    crate::reach::expire(&conn).unwrap();
    assert_eq!(store::restored::anchor(&conn).unwrap(), None);
    store::restored::hold_unseen(&conn, None).unwrap();
    assert_eq!(
        store::restored::log_check(&conn).unwrap(),
        Some(store::restored::LogCheck {
            cursor: 41,
            anchor: 41,
            print: "print".into(),
        })
    );
}

#[test]
fn a_check_after_a_replay_compares_purges_from_the_position_the_expiry_kept() {
    // The replay's progress is past a purge another client made after the kept position.
    let conn = copy();
    followed(&conn);
    crate::reach::expire(&conn).unwrap();
    store::log_progressed(
        &conn,
        store::LogProgress {
            cursor: "60".into(),
            fingerprint: Some("fedcba9876543210fedcba9876543210".into()),
            print: "later".into(),
            unread: false,
        },
    )
    .unwrap();
    assert_eq!(
        store::log_position(&conn).unwrap().unwrap().reading().0,
        "60",
        "the next read starts from the progress"
    );
    store::restored::hold_unseen(&conn, None).unwrap();
    assert_eq!(
        store::restored::log_check(&conn).unwrap(),
        Some(store::restored::LogCheck {
            cursor: 41,
            anchor: 41,
            print: "print".into(),
        })
    );
}

#[test]
fn a_key_that_reads_only_a_subtype_reads_as_reading_the_type() {
    use crate::scripted::*;
    // The witness: a key that reads nothing beneath the note is refused the listing, and the note is not set aside.
    for (listing, set_aside_note) in [
        (json(200, r#"{"data":[],"next_cursor":null}"#), true),
        (refusal(403, "type_not_permitted"), false),
    ] {
        let server = Scripted::start();
        let dir = tempfile::tempdir().unwrap();
        let core = crate::Core::open(
            dir.path().join("copy.sqlite"),
            Some(crate::Server {
                url: server.url(),
                key: "k".into(),
            }),
        )
        .unwrap();
        server.on_query("/items", "type=core.note", vec![listing]);
        let mut narrowed = catalog(&["core.note"], &[]);
        narrowed.types.push(testing::wire_type(
            "core.note.meeting",
            Some("core.note"),
            Some("title"),
        ));
        let reach = Readable::asked(
            core.http().unwrap(),
            &narrowed,
            &["core.note".to_string()].into(),
            &Default::default(),
        )
        .unwrap();
        let conn = copy();
        conn.execute("DELETE FROM answer_receipts WHERE id <> 'n'", [])
            .unwrap();
        store::restored::hold_unseen(&conn, Some(&reach)).unwrap();
        assert_eq!(set_aside(&conn).contains(&"n".to_string()), set_aside_note);
    }
}
