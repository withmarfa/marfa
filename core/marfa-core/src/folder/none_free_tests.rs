//! Where no numbered name beside a contested path is free.

use serde_json::json;

use super::old_buffer_tests::{World, X, Y};
use super::*;

const NONE_FREE: &str = "* (*).md";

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
    assert_eq!(pulled.unwritten, 1, "{pulled:?}");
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
