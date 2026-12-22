//! Where no numbered name beside a contested path is free.

use serde_json::json;

use super::old_buffer_tests::{World, X, Y};
use super::*;
use crate::store;

const NONE_FREE: &str = "* (*).md";

/// X's file is written and bound at `path`; then Y, placed there earlier, claims the path.
fn claimed_from_settled(ignore: &[&str], path: &str) -> World {
    let world = World::under(json!({ "query": {}, "ignore": ignore }), &[]);
    world.arrive(1, (X, path, "x one"));
    world.folder.pull().unwrap();
    world.settle();
    assert_eq!(
        state::bound_to_item(&world.folder.core.conn().unwrap(), X)
            .unwrap()
            .unwrap()
            .path,
        path
    );
    world.arrive(0, (Y, path, "y one"));
    world.folder.scan().unwrap();
    world
}

fn changed_elsewhere(world: &World, id: &str, body: &str) {
    let held = world.folder.core.get(id).unwrap().unwrap();
    let mut properties = held.properties.clone();
    properties.insert("body".into(), json!(body));
    let mut item = store::testing::wire_item(
        id,
        "core.note",
        "active",
        "2026-03-01T00:00:00Z",
        Value::Object(properties),
    );
    item.version = held.version + 1;
    let conn = world.folder.core.conn().unwrap();
    let catalog = crate::catalog::load(&conn).unwrap();
    store::put_server_item(&conn, &item, None, &catalog).unwrap();
}

fn unwritten(pulled: &PullReport) -> Vec<(String, String)> {
    pulled
        .flagged
        .iter()
        .filter(|flagged| flagged.flag == "unwritten")
        .map(|flagged| {
            (
                flagged.item.clone().unwrap_or_default(),
                flagged.reason.clone(),
            )
        })
        .collect()
}

#[test]
fn a_settled_item_keeps_its_path_and_its_changes_where_no_numbered_name_is_free() {
    // The witness: with a number free, the settled item gives way to the one placed first.
    let world = claimed_from_settled(&[], "Shared.md");
    world.folder.pull().unwrap();
    assert_eq!(
        world.files(),
        [
            ("Shared (2).md".to_string(), X.to_string()),
            ("Shared.md".to_string(), Y.to_string())
        ]
    );

    let world = claimed_from_settled(&[NONE_FREE], "Shared.md");
    let pulled = world.folder.pull().unwrap();
    assert_eq!(world.files(), [("Shared.md".to_string(), X.to_string())]);
    let reasons = unwritten(&pulled);
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert_eq!(reasons[0].0, Y);
    assert!(reasons[0].1.contains("another item's file"), "{reasons:?}");
    assert_eq!(pulled.unwritten, 1);

    changed_elsewhere(&world, X, "changed elsewhere");
    let pulled = world.folder.pull().unwrap();
    assert_eq!(pulled.rewritten, 1, "{pulled:?}");
    assert!(
        world
            .read("Shared.md")
            .unwrap()
            .contains("changed elsewhere")
    );
    assert_eq!(world.files(), [("Shared.md".to_string(), X.to_string())]);
    assert_eq!(unwritten(&pulled).len(), 1);
    assert_eq!(world.body(Y), "y one");
    assert_eq!(world.state(Y), ItemState::Active);
    assert_eq!(world.deletes(), 0);
}

#[test]
fn a_nested_path_with_no_free_numbered_name_asks_the_lists_before_the_disk() {
    let world = World::under(json!({ "query": {}, "ignore": [NONE_FREE] }), &[]);
    std::fs::create_dir_all(world.path("a/b/c")).unwrap();
    world.arrive(0, (X, "a/b/c/Shared.md", "x one"));
    world.arrive(1, (Y, "a/b/c/Shared.md", "y one"));
    let before = test_support::disk_looks();
    let pulled = world.folder.pull().unwrap();
    let looks = test_support::disk_looks() - before;
    assert!(world.read("a/b/c/Shared.md").unwrap().contains(X));
    assert_eq!(unwritten(&pulled).len(), 1, "{pulled:?}");
    assert!(looks < 100, "the pull looked at the disk {looks} times");
}

#[test]
fn a_replaced_files_item_keeps_its_placement_where_the_lists_leave_out_every_numbered_name() {
    for (ignore, moved_to) in [(&[][..], "Other (2).md"), (&[NONE_FREE][..], "Other.md")] {
        let mut world = World::under(
            json!({ "query": {}, "ignore": ignore }),
            &[(X, "Other.md", "x one"), (Y, "Y.md", "y one")],
        );
        let old = world.read("Other.md").unwrap();
        world.place(X, "Moved.md");
        world.place(Y, "Other.md");
        world.save("Other.md", &old.replace("x one", "x one more"), false);
        world.folder.scan().unwrap();
        let edited = world
            .read("Moved.md")
            .unwrap()
            .replace("x one more", "x edit");
        std::fs::write(world.path("Moved.md"), edited).unwrap();
        world.save("Other.md", &old.replace("x one", "x stale"), false);
        world.folder.scan().unwrap();
        world.folder.scan().unwrap();
        world.folder.pull().unwrap();
        let placed = world.folder.placement(Y).unwrap().unwrap();
        assert_eq!(
            placement::path_of(&placed),
            Some(moved_to),
            "ignoring {ignore:?}"
        );
        assert!(world.read("Other.md").unwrap().contains("x stale"));
        assert_eq!(world.body(Y), "y one");
        assert_eq!(world.state(Y), ItemState::Active);
        assert_eq!(world.deletes(), 0);
    }
}
