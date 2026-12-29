use rusqlite::{Connection, params};
use serde_json::json;

use crate::model::Item;
use crate::restored::Lost;
use crate::store::{self, testing};
use marfa_rules::wire::WireCatalog;

const BACKUP: &str = "2026-03-01T00:00:00.000Z";
const DELETED: &str = "2026-03-02T00:00:00.000Z";
const RESTORED: &str = "2026-03-03T00:00:00.000Z";
const TRASHED_AGAIN: &str = "2026-03-04T00:00:00.000Z";

struct Row<'a> {
    id: &'a str,
    state: &'a str,
    at: &'a str,
    read_only: bool,
    r#type: &'a str,
}

fn row<'a>(id: &'a str, state: &'a str, at: &'a str) -> Row<'a> {
    Row {
        id,
        state,
        at,
        read_only: false,
        r#type: "core.note",
    }
}

fn copy() -> Connection {
    let conn = testing::conn();
    let edge_type = |id: &str, mode: &str| {
        json!({
            "id": id, "cardinality": "many-to-many", "written_from": "from",
            "from_type_constraints": ["*"], "to_type_constraints": ["*"],
            "cascade_on_delete": mode, "property_schema": {}, "shipped": true
        })
    };
    store::replace_catalog(
        &conn,
        &WireCatalog {
            types: vec![testing::wire_type("core.note", None, Some("title"))],
            edge_types: vec![
                edge_type("parent-of", "cascade"),
                edge_type("comments-on", "with-hosts"),
                edge_type("references", "orphan"),
            ],
        },
    )
    .unwrap();
    conn
}

fn put(conn: &Connection, rows: &[Row<'_>]) {
    for held in rows {
        let mut item = testing::wire_item(held.id, held.r#type, held.state, BACKUP, json!({}));
        item.updated_at = held.at.into();
        item.read_only = held.read_only;
        if held.state == "trashed" {
            item.trashed_at = Some(held.at.into());
        }
        store::upsert_item(conn, &item, None, &Default::default()).unwrap();
    }
}

fn link(conn: &Connection, edges: &[(&str, &str, &str)]) {
    for (from, to, kind) in edges {
        let id = format!("{from}-{kind}-{to}");
        store::upsert_edge(conn, &testing::wire_edge(&id, from, to, kind)).unwrap();
    }
}

/// This device's answered delete of `id`, with the time an event showed it, if one did.
fn deleted(conn: &Connection, id: &str, at: Option<&str>) {
    conn.execute(
        "INSERT INTO answer_receipts (write_id, subject, id, version, updated_at, removal, answered_at,
                                      seen, kind, body, base)
         VALUES (?1, 'item', ?2, 1, ?3, 1, ?4, ?5, 'delete_item', '{}', 'unproven')",
        params![
            format!("delete {id}"),
            id,
            at,
            store::now_millis(),
            at.is_some()
        ],
    )
    .unwrap();
}

/// The server a backup restored: each row as it stood at the backup, filling the copy again.
fn filled(conn: &Connection, ids: &[&str], edges: &[(&str, &str, &str)], cleared: bool) {
    if cleared {
        conn.execute_batch("DELETE FROM edges; DELETE FROM items;")
            .unwrap();
    }
    let rows: Vec<Row<'_>> = ids.iter().map(|id| row(id, "active", BACKUP)).collect();
    put(conn, &rows);
    link(conn, edges);
}

fn server_item(id: &str) -> Item {
    let mut wire = testing::wire_item(id, "core.note", "active", BACKUP, json!({}));
    wire.updated_at = BACKUP.into();
    Item::from_wire(wire, Vec::new()).unwrap()
}

fn put_back(conn: &Connection, root: &str) -> Vec<(String, String)> {
    let catalog = crate::catalog::load(conn).unwrap();
    crate::restored::keep(conn, &catalog, Some(Lost::removing(server_item(root)))).unwrap();
    let mut queued: Vec<(String, String)> = conn
        .prepare("SELECT kind, item_id FROM queue ORDER BY seq")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    queued.sort();
    queued
}

fn kinds(queued: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut queued: Vec<(String, String)> = queued
        .iter()
        .map(|(kind, id)| (kind.to_string(), id.to_string()))
        .collect();
    queued.sort();
    queued
}

const TREE: &[(&str, &str, &str)] = &[
    ("p", "c", "parent-of"),
    ("p", "d", "parent-of"),
    ("c", "e", "parent-of"),
];

#[test]
fn a_delete_whose_reach_nobody_took_out_of_the_bin_goes_back_as_one_transition() {
    let conn = copy();
    put(
        &conn,
        &[
            row("p", "trashed", DELETED),
            row("c", "trashed", DELETED),
            row("d", "trashed", DELETED),
            row("e", "trashed", DELETED),
        ],
    );
    link(&conn, TREE);
    deleted(&conn, "p", Some(DELETED));
    store::restored::hold_copy(&conn).unwrap();
    filled(&conn, &["p", "c", "d", "e"], TREE, true);
    assert_eq!(put_back(&conn, "p"), kinds(&[("transition_item", "p")]));
}

#[test]
fn a_child_another_writer_restored_after_this_device_s_delete_stays_out_of_the_bin() {
    for (case, read_only, kind) in [
        ("an item", false, "core.note"),
        ("a read-only item", true, "core.note"),
        ("a system item", false, "system.view"),
    ] {
        let conn = copy();
        put(
            &conn,
            &[
                row("p", "trashed", DELETED),
                Row {
                    read_only,
                    r#type: kind,
                    ..row("c", "active", RESTORED)
                },
                row("d", "trashed", DELETED),
                row("e", "active", RESTORED),
            ],
        );
        link(&conn, TREE);
        deleted(&conn, "p", Some(DELETED));
        store::restored::hold_copy(&conn).unwrap();
        filled(&conn, &["p", "c", "d", "e"], TREE, true);
        assert_eq!(
            put_back(&conn, "p"),
            kinds(&[("trash_named_item", "d"), ("trash_named_item", "p")]),
            "{case}"
        );
    }
}

#[test]
fn a_child_restored_since_stays_out_of_the_bin_where_only_unseen_writes_were_set_aside() {
    let conn = copy();
    put(
        &conn,
        &[
            row("p", "trashed", DELETED),
            row("c", "active", RESTORED),
            row("d", "trashed", DELETED),
            row("e", "active", RESTORED),
            row("edited", "active", RESTORED),
        ],
    );
    link(&conn, TREE);
    deleted(&conn, "p", Some(DELETED));
    conn.execute(
        "INSERT INTO answer_receipts (write_id, subject, id, version, updated_at, removal, answered_at,
                                      seen, kind, body, base)
         VALUES ('edit', 'item', 'edited', 2, ?1, 0, ?2, 0, 'update_item', '{}', 'unproven')",
        params![RESTORED, store::now_millis()],
    )
    .unwrap();
    store::restored::hold_unseen(&conn, None).unwrap();
    filled(&conn, &["p", "c", "d", "e"], TREE, false);
    assert_eq!(
        put_back(&conn, "p"),
        kinds(&[("trash_named_item", "d"), ("trash_named_item", "p")])
    );
}

#[test]
fn a_part_another_writer_restored_after_this_device_s_delete_stays_out_of_the_bin() {
    let parts = &[("k", "p", "comments-on")];
    let conn = copy();
    put(
        &conn,
        &[row("p", "trashed", DELETED), row("k", "active", RESTORED)],
    );
    link(&conn, parts);
    deleted(&conn, "p", Some(DELETED));
    store::restored::hold_copy(&conn).unwrap();
    filled(&conn, &["p", "k"], parts, true);
    assert_eq!(put_back(&conn, "p"), kinds(&[("trash_named_item", "p")]));
}

#[test]
fn a_child_reached_through_an_edge_only_the_restored_server_holds_is_judged_too() {
    let conn = copy();
    put(
        &conn,
        &[row("p", "trashed", DELETED), row("c", "active", RESTORED)],
    );
    deleted(&conn, "p", Some(DELETED));
    store::restored::hold_copy(&conn).unwrap();
    filled(&conn, &["p", "c"], &[("p", "c", "parent-of")], true);
    assert_eq!(put_back(&conn, "p"), kinds(&[("trash_named_item", "p")]));
}

#[test]
fn an_item_another_writer_restored_after_this_device_s_delete_is_not_binned_again() {
    for read_only in [false, true] {
        let conn = copy();
        put(
            &conn,
            &[
                Row {
                    read_only,
                    ..row("p", "active", RESTORED)
                },
                row("c", "active", RESTORED),
            ],
        );
        link(&conn, &[("p", "c", "parent-of")]);
        deleted(&conn, "p", Some(DELETED));
        store::restored::hold_copy(&conn).unwrap();
        filled(&conn, &["p", "c"], &[("p", "c", "parent-of")], true);
        assert_eq!(put_back(&conn, "p"), kinds(&[]), "read only: {read_only}");
    }
}

#[test]
fn an_item_another_writer_restored_and_trashed_alone_since_goes_back_alone() {
    for read_only in [false, true] {
        let conn = copy();
        put(
            &conn,
            &[
                Row {
                    read_only,
                    ..row("p", "trashed", TRASHED_AGAIN)
                },
                row("c", "active", RESTORED),
            ],
        );
        link(&conn, &[("p", "c", "parent-of")]);
        deleted(&conn, "p", Some(DELETED));
        store::restored::hold_copy(&conn).unwrap();
        filled(&conn, &["p", "c"], &[("p", "c", "parent-of")], true);
        assert_eq!(
            put_back(&conn, "p"),
            kinds(&[("trash_named_item", "p")]),
            "read only: {read_only}"
        );
    }
}

#[test]
fn a_delete_takes_back_a_child_the_copy_never_saw_go_or_does_not_hold() {
    // No event showed the delete, so the copy still holds the child active from before it.
    let conn = copy();
    put(
        &conn,
        &[row("p", "trashed", DELETED), row("c", "active", BACKUP)],
    );
    link(
        &conn,
        &[("p", "c", "parent-of"), ("p", "unheld", "parent-of")],
    );
    deleted(&conn, "p", None);
    store::restored::hold_copy(&conn).unwrap();
    filled(&conn, &["p", "c"], &[("p", "c", "parent-of")], true);
    assert_eq!(put_back(&conn, "p"), kinds(&[("transition_item", "p")]));
}

#[test]
fn a_child_a_waiting_restore_takes_out_of_the_bin_stays_out_of_it() {
    let conn = copy();
    put(
        &conn,
        &[
            row("p", "trashed", DELETED),
            row("c", "trashed", DELETED),
            row("d", "trashed", DELETED),
        ],
    );
    link(&conn, &[("p", "c", "parent-of"), ("p", "d", "parent-of")]);
    deleted(&conn, "p", Some(DELETED));
    store::restored::hold_copy(&conn).unwrap();
    filled(
        &conn,
        &["p", "c", "d"],
        &[("p", "c", "parent-of"), ("p", "d", "parent-of")],
        true,
    );
    conn.execute(
        "INSERT INTO queue (id, kind, item_id, idempotency_key, payload, queued_at, base_version)
         VALUES ('restore c', 'restore_item', 'c', 'k', '{}', ?1, 1)",
        [BACKUP],
    )
    .unwrap();
    let queued = put_back(&conn, "p");
    assert!(
        queued.contains(&("trash_named_item".into(), "p".into())),
        "{queued:?}"
    );
    assert!(
        queued.contains(&("trash_named_item".into(), "d".into())),
        "{queued:?}"
    );
    assert!(
        !queued.contains(&("trash_named_item".into(), "c".into())),
        "{queued:?}"
    );
    assert!(
        !queued.iter().any(|(kind, _)| kind == "transition_item"),
        "{queued:?}"
    );
}

#[test]
fn a_comparison_that_set_nothing_aside_judges_by_the_copy_as_it_stands() {
    let conn = copy();
    put(
        &conn,
        &[row("p", "trashed", DELETED), row("c", "active", RESTORED)],
    );
    link(&conn, &[("p", "c", "parent-of")]);
    deleted(&conn, "p", Some(DELETED));
    assert_eq!(put_back(&conn, "p"), kinds(&[("trash_named_item", "p")]));
    let witness = copy();
    put(
        &witness,
        &[row("p", "trashed", DELETED), row("c", "trashed", DELETED)],
    );
    link(&witness, &[("p", "c", "parent-of")]);
    deleted(&witness, "p", Some(DELETED));
    assert_eq!(put_back(&witness, "p"), kinds(&[("transition_item", "p")]));
}

#[test]
fn a_trash_answered_after_the_copy_was_set_aside_is_judged_whole() {
    let conn = copy();
    put(
        &conn,
        &[row("p", "active", BACKUP), row("c", "active", RESTORED)],
    );
    link(&conn, &[("p", "c", "parent-of")]);
    conn.execute(
        "INSERT INTO answer_receipts (write_id, subject, id, version, updated_at, removal, answered_at,
                                      seen, kind, body, base)
         VALUES ('earlier', 'item', 'other', 1, ?1, 1, ?2, 1, 'delete_item', '{}', 'unproven')",
        params![DELETED, store::now_millis()],
    )
    .unwrap();
    store::restored::hold_copy(&conn).unwrap();
    // Answered on a later millisecond of the store's clock than the set-aside.
    std::thread::sleep(std::time::Duration::from_millis(2));
    deleted(&conn, "p", Some(DELETED));
    filled(&conn, &["p", "c"], &[("p", "c", "parent-of")], true);
    assert_eq!(put_back(&conn, "p"), kinds(&[("transition_item", "p")]));
}

#[test]
fn a_part_with_a_host_left_out_of_the_bin_is_not_named_beside_a_kept_child() {
    let edges = &[
        ("p", "c", "parent-of"),
        ("shared", "p", "comments-on"),
        ("shared", "h", "comments-on"),
        ("own", "p", "comments-on"),
    ];
    let conn = copy();
    put(
        &conn,
        &[
            row("p", "trashed", DELETED),
            row("c", "active", RESTORED),
            row("h", "active", BACKUP),
            row("shared", "active", BACKUP),
            row("own", "trashed", DELETED),
        ],
    );
    link(&conn, edges);
    deleted(&conn, "p", Some(DELETED));
    store::restored::hold_copy(&conn).unwrap();
    filled(&conn, &["p", "c", "h", "shared", "own"], edges, true);
    assert_eq!(
        put_back(&conn, "p"),
        kinds(&[("trash_named_item", "own"), ("trash_named_item", "p")])
    );
}

#[test]
fn a_delete_the_copy_still_holds_its_row_from_before_is_put_back_whole_with_its_reach() {
    // The row from before the delete stays beneath the trashed one, as after an answered delete whose read-back a restored server refused, or a stop after the verdict.
    for read_only in [false, true] {
        let conn = copy();
        put(
            &conn,
            &[
                Row {
                    read_only,
                    ..row("p", "active", BACKUP)
                },
                row("c", "active", BACKUP),
            ],
        );
        link(&conn, &[("p", "c", "parent-of")]);
        store::hold_beneath_item(&conn, "p").unwrap();
        put(
            &conn,
            &[
                Row {
                    read_only,
                    ..row("p", "trashed", DELETED)
                },
                row("c", "trashed", DELETED),
            ],
        );
        assert_eq!(
            store::beneath_item(&conn, "p")
                .unwrap()
                .map(|item| item.state),
            Some(crate::model::ItemState::Active),
            "read only: {read_only}"
        );
        deleted(&conn, "p", None);
        store::restored::hold_copy(&conn).unwrap();
        filled(&conn, &["p", "c"], &[("p", "c", "parent-of")], true);
        assert_eq!(
            put_back(&conn, "p"),
            kinds(&[("transition_item", "p")]),
            "read only: {read_only}"
        );
    }
}

#[test]
fn an_item_held_out_of_the_bin_from_no_later_than_this_device_s_delete_is_binned_again() {
    let conn = copy();
    put(
        &conn,
        &[row("p", "active", BACKUP), row("c", "active", BACKUP)],
    );
    link(&conn, &[("p", "c", "parent-of")]);
    deleted(&conn, "p", Some(DELETED));
    store::restored::hold_copy(&conn).unwrap();
    filled(&conn, &["p", "c"], &[("p", "c", "parent-of")], true);
    assert_eq!(put_back(&conn, "p"), kinds(&[("transition_item", "p")]));
    // Witness: the same item taken out of the bin after the delete stays out.
    let witness = copy();
    put(
        &witness,
        &[row("p", "active", RESTORED), row("c", "active", RESTORED)],
    );
    link(&witness, &[("p", "c", "parent-of")]);
    deleted(&witness, "p", Some(DELETED));
    store::restored::hold_copy(&witness).unwrap();
    filled(&witness, &["p", "c"], &[("p", "c", "parent-of")], true);
    assert_eq!(put_back(&witness, "p"), kinds(&[]));
}

#[test]
fn a_note_out_of_the_bin_since_before_its_folder_s_unread_delete_goes_back_there_with_it() {
    let conn = copy();
    put(
        &conn,
        &[row("p", "active", BACKUP), row("c", "active", RESTORED)],
    );
    link(&conn, &[("p", "c", "parent-of")]);
    deleted(&conn, "p", None);
    conn.execute("UPDATE answer_receipts SET known_at_send = ?1", [BACKUP])
        .unwrap();
    store::restored::hold_copy(&conn).unwrap();
    filled(&conn, &["p", "c"], &[("p", "c", "parent-of")], true);
    assert_eq!(put_back(&conn, "p"), kinds(&[("transition_item", "p")]));
}

#[test]
fn an_item_taken_out_of_the_bin_and_then_written_on_the_restored_server_is_not_binned_again() {
    let conn = copy();
    put(&conn, &[row("p", "active", RESTORED)]);
    deleted(&conn, "p", None);
    conn.execute("UPDATE answer_receipts SET known_at_send = ?1", [BACKUP])
        .unwrap();
    store::restored::hold_copy(&conn).unwrap();
    filled(&conn, &["p"], &[], true);
    assert_eq!(put_back(&conn, "p"), kinds(&[]));
}

#[test]
fn a_removal_answered_once_the_copy_was_set_aside_is_kept_through_the_comparison() {
    let conn = copy();
    put(&conn, &[row("p", "active", RESTORED)]);
    deleted(&conn, "p", Some(DELETED));
    store::restored::hold_copy(&conn).unwrap();
    filled(&conn, &["p"], &[], true);
    conn.execute(
        "INSERT INTO answer_receipts (write_id, subject, id, version, removal, answered_at, seen, kind,
                                      body, base, known_at_send)
         VALUES ('again', 'item', 'p', 1, 1, ?1, 0, 'delete_item', '{}', 'unproven', ?2)",
        params![store::now_millis() + 5, DELETED],
    )
    .unwrap();
    store::restored::release_held_states(&conn).unwrap();
    let kept: Vec<String> = conn
        .prepare("SELECT write_id FROM answer_receipts")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(kept, ["again"]);
}

#[test]
fn an_item_a_waiting_restore_takes_out_of_the_bin_is_not_binned_again() {
    let conn = copy();
    put(
        &conn,
        &[row("p", "active", BACKUP), row("c", "active", BACKUP)],
    );
    link(&conn, &[("p", "c", "parent-of")]);
    deleted(&conn, "p", None);
    conn.execute(
        "INSERT INTO queue (id, kind, item_id, idempotency_key, payload, queued_at, base_version)
         VALUES ('restore p', 'restore_item', 'p', 'k', '{}', ?1, 1)",
        [BACKUP],
    )
    .unwrap();
    store::restored::hold_copy(&conn).unwrap();
    filled(&conn, &["p", "c"], &[("p", "c", "parent-of")], true);
    let queued = put_back(&conn, "p");
    assert!(
        !queued.iter().any(|(kind, _)| kind != "restore_item"),
        "{queued:?}"
    );
}
