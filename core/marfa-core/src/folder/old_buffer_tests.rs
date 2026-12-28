//! An old buffer of one note saved over the file another note holds: the other note keeps its text and its file.

use serde_json::json;

use super::placement::PLACEMENT_EDGE;
use super::test_support::folder_with;
use super::*;
use crate::store::{self, meta_set};

pub(super) const X: &str = "01a00000-0000-7000-8000-0000000000c1";
pub(super) const Y: &str = "01a00000-0000-7000-8000-0000000000c2";
pub(super) const Z: &str = "01a00000-0000-7000-8000-0000000000c3";

pub(super) fn edge_of(id: &str) -> String {
    format!("01a00000-0000-7000-8000-0000000000e{}", &id[id.len() - 1..])
}

pub(super) fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            std::fs::create_dir_all(&target).unwrap();
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

pub(super) struct World {
    pub(super) dir: tempfile::TempDir,
    pub(super) folder: Folder,
    pub(super) edge_version: i64,
}

impl World {
    /// Notes placed at the given paths, pulled and settled.
    pub(super) fn of(notes: &[(&str, &str, &str)]) -> World {
        World::under(json!({ "query": {} }), notes)
    }

    /// Notes placed at the given paths of a folder with `settings`, pulled and settled.
    pub(super) fn under(settings: Value, notes: &[(&str, &str, &str)]) -> World {
        World::in_folder("01a00000-0000-7000-8000-000000000001", settings, notes)
    }

    /// Notes placed at the given paths of the folder `id` with `settings`, pulled and settled.
    pub(super) fn in_folder(id: &str, settings: Value, notes: &[(&str, &str, &str)]) -> World {
        let (dir, folder) = folder_with(id, settings, None);
        {
            let conn = folder.core.conn().unwrap();
            meta_set(&conn, store::META_EVENT_CURSOR, "10").unwrap();
            meta_set(&conn, crate::reach::FENCE, crate::scripted::FENCE).unwrap();
            meta_set(&conn, store::META_INSTANCE_ID, crate::scripted::INSTANCE).unwrap();
            meta_set(&conn, store::META_SLICE_TYPES, "[\"core.note\"]").unwrap();
            meta_set(&conn, store::META_SLICE_TIER, "library").unwrap();
        }
        let world = World {
            dir,
            folder,
            edge_version: 1,
        };
        for (at, note) in notes.iter().enumerate() {
            world.arrive(at, *note);
        }
        world.folder.pull().unwrap();
        world.settle();
        world
    }

    /// The server holds the note `id`, placed at `path` as the folder's `at`th placement.
    pub(super) fn arrive(&self, at: usize, (id, path, body): (&str, &str, &str)) {
        let conn = self.folder.core.conn().unwrap();
        let catalog = crate::catalog::load(&conn).unwrap();
        let title = path.trim_end_matches(".md");
        let mut item = store::testing::note(id, title, body, "2026-01-01T00:00:00Z");
        item.version = 1;
        crate::reach::set_listed(&conn, id, true).unwrap();
        store::testing::put_event_item(&conn, &item, None, &catalog).unwrap();
        let mut placed =
            store::testing::wire_edge(&edge_of(id), id, &self.folder.folder, PLACEMENT_EDGE);
        placed.properties.insert("path".into(), json!(path));
        placed.created_at = format!("2020-01-0{}T00:00:00Z", at + 1);
        store::put_server_edge(&conn, &placed).unwrap();
    }

    /// A settled world copied into a folder of its own and opened again.
    pub(super) fn copied(from: &std::path::Path, edge_version: i64) -> World {
        let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        copy_tree(from, dir.path());
        let folder = Folder::open(dir.path(), None).unwrap();
        folder.scan().unwrap();
        World {
            dir,
            folder,
            edge_version,
        }
    }

    pub(super) fn settle(&self) {
        for _ in 0..2 {
            self.folder.scan().unwrap();
            self.folder.pull().unwrap();
        }
        self.folder.scan().unwrap();
    }

    /// The server places the note at `path`.
    pub(super) fn serve(&mut self, id: &str, path: &str) {
        self.edge_version += 1;
        {
            let conn = self.folder.core.conn().unwrap();
            let mut placed =
                store::testing::wire_edge(&edge_of(id), id, &self.folder.folder, PLACEMENT_EDGE);
            placed.properties.insert("path".into(), json!(path));
            placed.version = self.edge_version;
            placed.created_at = {
                let was = store::edge_by_id(&conn, &edge_of(id)).unwrap().unwrap();
                was.created_at
            };
            placed.updated_at = format!("2026-02-01T00:00:{:02}Z", self.edge_version);
            store::put_server_edge(&conn, &placed).unwrap();
        }
    }

    /// The server places the note at `path`, and a pull moves its file there.
    pub(super) fn place(&mut self, id: &str, path: &str) {
        self.serve(id, path);
        self.folder.scan().unwrap();
        self.folder.pull().unwrap();
    }

    /// Another client puts the note in `state`, such as the bin, and a pull removes its file.
    pub(super) fn state_elsewhere(&self, id: &str, state: &str) {
        self.serve_state(id, state);
        self.folder.scan().unwrap();
        self.folder.pull().unwrap();
        self.folder.scan().unwrap();
    }

    /// The server holds the note in `state`, as another client left it.
    pub(super) fn serve_state(&self, id: &str, state: &str) {
        let held = self.folder.core.get(id).unwrap().unwrap();
        let mut item = store::testing::wire_item(
            id,
            "core.note",
            state,
            "2026-03-01T00:00:00Z",
            Value::Object(held.properties.clone()),
        );
        item.version = held.version + 1;
        {
            let conn = self.folder.core.conn().unwrap();
            let catalog = crate::catalog::load(&conn).unwrap();
            store::testing::put_event_item(&conn, &item, None, &catalog).unwrap();
        }
    }

    pub(super) fn path(&self, name: &str) -> std::path::PathBuf {
        self.dir.path().join(name)
    }

    pub(super) fn read(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.path(name)).ok()
    }

    /// The editor saves a buffer over `name`, in place or as a temporary file renamed over it.
    pub(super) fn save(&self, name: &str, text: &str, atomic: bool) {
        if atomic {
            let temp = self.path(&format!("{name}.saving"));
            std::fs::write(&temp, text).unwrap();
            std::fs::rename(&temp, self.path(name)).unwrap();
        } else {
            let file = std::fs::File::options()
                .write(true)
                .truncate(true)
                .create(true)
                .open(self.path(name))
                .unwrap();
            std::io::Write::write_all(&mut &file, text.as_bytes()).unwrap();
        }
    }

    pub(super) fn body(&self, id: &str) -> String {
        let item = self.folder.core.get(id).unwrap().unwrap();
        item.properties
            .get("body")
            .and_then(Value::as_str)
            .unwrap()
            .to_string()
    }

    pub(super) fn state_held(&self, id: &str) -> ItemState {
        store::items_by_ids(&self.folder.core.conn().unwrap(), &[id.to_string()])
            .unwrap()
            .pop()
            .unwrap()
            .state
    }

    pub(super) fn state(&self, id: &str) -> ItemState {
        self.folder.core.get(id).unwrap().unwrap().state
    }

    /// Each Markdown file with the item its ID line names.
    pub(super) fn files(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = std::fs::read_dir(self.dir.path())
            .unwrap()
            .filter_map(|entry| {
                let name = entry.unwrap().file_name().into_string().unwrap();
                name.ends_with(".md").then(|| {
                    let text = std::fs::read_to_string(self.path(&name)).unwrap();
                    let id = text
                        .lines()
                        .find_map(|line| line.strip_prefix("marfa_id: "))
                        .unwrap_or("none")
                        .to_string();
                    (name, id)
                })
            })
            .collect();
        out.sort();
        out
    }

    pub(super) fn deletes(&self) -> usize {
        self.folder
            .core
            .queue()
            .unwrap()
            .iter()
            .filter(|write| write.kind.deletes_item())
            .count()
    }
}

fn two_notes() -> World {
    World::of(&[(X, "Other.md", "x one"), (Y, "Y.md", "y one")])
}

/// The note X moved away from `Other.md`, and the note Y took that path.
fn y_in_the_place_of_x(moves: &[&str]) -> (World, String) {
    let mut world = two_notes();
    let old = world.read("Other.md").unwrap();
    for path in moves {
        world.place(X, path);
    }
    world.place(Y, "Other.md");
    assert_eq!(
        world.files(),
        [
            (moves[moves.len() - 1].to_string(), X.to_string()),
            ("Other.md".to_string(), Y.to_string())
        ]
    );
    (world, old)
}

fn nothing_lost(world: &World) {
    assert_eq!(world.state(Y), ItemState::Active);
    assert_eq!(world.state(X), ItemState::Active);
    assert_eq!(world.deletes(), 0);
    assert!(
        state::journaled(&world.folder.core.conn().unwrap())
            .unwrap()
            .is_empty()
    );
}

fn y_has_its_file(world: &World, at: &str) {
    let text = world.read(at).unwrap();
    assert!(text.contains(&format!("marfa_id: {Y}")), "{text}");
    assert!(text.contains("y one"), "{text}");
}

#[test]
fn an_old_buffer_saved_over_another_notes_file_is_taken_by_its_own_note() {
    for moves in [&["Moved.md"][..], &["Moved.md", "Final.md"]] {
        for atomic in [false, true] {
            let (world, old) = y_in_the_place_of_x(moves);
            let last = moves[moves.len() - 1];
            world.save("Other.md", &old.replace("x one", "x one more"), atomic);
            let report = world.folder.scan().unwrap();
            assert_eq!(report.created, 0, "{moves:?} {atomic}: {report:?}");
            assert_eq!(report.missing, 0, "{moves:?} {atomic}: {report:?}");
            assert_eq!(world.body(X), "x one more", "{moves:?} {atomic}");
            assert_eq!(world.body(Y), "y one", "{moves:?} {atomic}");
            assert!(world.read(last).unwrap().contains("x one more"));
            world.settle();
            assert_eq!(
                world.files(),
                [
                    (last.to_string(), X.to_string()),
                    ("Other.md".to_string(), Y.to_string())
                ],
                "{moves:?} {atomic}"
            );
            y_has_its_file(&world, "Other.md");
            nothing_lost(&world);
        }
    }
}

#[test]
fn a_buffer_that_kept_growing_is_taken_whole() {
    let (world, old) = y_in_the_place_of_x(&["Moved.md", "Final.md"]);
    world.save("Other.md", &old.replace("x one", "x one\nand more"), false);
    world.folder.scan().unwrap();
    assert_eq!(world.body(X), "x one\nand more");
    assert_eq!(world.body(Y), "y one");
    world.settle();
    y_has_its_file(&world, "Other.md");
    nothing_lost(&world);
}

#[test]
fn a_save_newer_than_the_moved_note_is_a_copy_and_the_note_keeps_its_file() {
    let (world, old) = y_in_the_place_of_x(&["Moved.md", "Final.md"]);
    world.save(
        "Other.md",
        &old.replace("marfa_version: 1", "marfa_version: 9")
            .replace("x one", "x newer"),
        false,
    );
    let report = world.folder.scan().unwrap();
    assert_eq!(report.created, 1, "{report:?}");
    assert_eq!(world.body(X), "x one");
    assert_eq!(world.body(Y), "y one");
    world.settle();
    let files = world.files();
    assert_eq!(files.len(), 3, "{files:?}");
    assert!(world.read("Other.md").unwrap().contains("x newer"));
    let again = files
        .iter()
        .find(|(_, id)| id == Y)
        .map(|(name, _)| name.clone())
        .unwrap();
    assert_ne!(again, "Other.md");
    y_has_its_file(&world, &again);
    nothing_lost(&world);
}

#[test]
fn a_save_is_held_while_the_moved_note_holds_an_edit_and_the_other_note_keeps_its_file() {
    let (world, old) = y_in_the_place_of_x(&["Moved.md", "Final.md"]);
    let edited = world.read("Final.md").unwrap().replace("x one", "x edit");
    std::fs::write(world.path("Final.md"), edited).unwrap();
    world.save("Other.md", &old.replace("x one", "x stale"), false);
    let report = world.folder.scan().unwrap();
    assert_eq!(report.created, 0, "{report:?}");
    assert!(
        report
            .flagged
            .iter()
            .any(|flagged| flagged.flag == "waiting"),
        "{report:?}"
    );
    assert_eq!(world.body(Y), "y one");
    world.settle();
    assert!(world.read("Other.md").unwrap().contains("x stale"));
    let files = world.files();
    let again = files
        .iter()
        .find(|(_, id)| id == Y)
        .map(|(name, _)| name.clone())
        .expect("the other note has its file again");
    assert_ne!(again, "Other.md");
    y_has_its_file(&world, &again);
    nothing_lost(&world);
}

#[test]
fn a_scan_that_keeps_files_leaves_the_save_and_sends_nothing_for_the_other_note() {
    let (world, old) = y_in_the_place_of_x(&["Moved.md", "Final.md"]);
    world.save("Other.md", &old.replace("x one", "x one more"), false);
    let report = world.folder.scan_keeping_files().unwrap();
    assert_eq!((report.created, report.updated), (0, 0), "{report:?}");
    assert_eq!(world.body(Y), "y one");
    assert!(world.read("Other.md").unwrap().contains("x one more"));
    world.folder.scan().unwrap();
    assert_eq!(world.body(X), "x one more");
    world.settle();
    y_has_its_file(&world, "Other.md");
    nothing_lost(&world);
}

#[test]
fn a_restart_between_the_fold_and_the_other_notes_new_file_counts_nothing_missing() {
    let (world, old) = y_in_the_place_of_x(&["Moved.md"]);
    world.save("Other.md", &old.replace("x one", "x one more"), false);
    world.folder.scan().unwrap();
    let World { dir, folder, .. } = world;
    drop(folder);
    let folder = Folder::open(dir.path(), None).unwrap();
    let world = World {
        dir,
        folder,
        edge_version: 9,
    };
    let report = world.folder.scan().unwrap();
    assert_eq!((report.missing, report.deleted), (0, 0), "{report:?}");
    world.settle();
    y_has_its_file(&world, "Other.md");
    nothing_lost(&world);
}

#[test]
fn a_copy_of_one_note_made_over_another_notes_file_is_a_copy_and_the_note_keeps_its_file() {
    let world = two_notes();
    let copy = world.read("Other.md").unwrap();
    world.save("Y.md", &copy, false);
    let report = world.folder.scan().unwrap();
    assert_eq!(report.created, 1, "{report:?}");
    assert_eq!(world.body(X), "x one");
    assert_eq!(world.body(Y), "y one");
    world.folder.pull().unwrap();
    world.settle();
    let files = world.files();
    assert_eq!(files.len(), 3, "{files:?}");
    assert!(world.read("Y.md").unwrap().contains("x one"));
    let again = files
        .iter()
        .find(|(_, id)| id == Y)
        .map(|(name, _)| name.clone())
        .unwrap();
    y_has_its_file(&world, &again);
    nothing_lost(&world);
}

#[test]
fn a_file_the_person_made_at_an_old_path_of_a_moved_note_with_a_newer_line_is_a_new_note() {
    let (world, old) = y_in_the_place_of_x(&["Moved.md", "Final.md"]);
    std::fs::rename(world.path("Other.md"), world.path("Y kept.md")).unwrap();
    world.folder.scan().unwrap();
    world.save(
        "Other.md",
        &old.replace("marfa_version: 1", "marfa_version: 4"),
        false,
    );
    let report = world.folder.scan().unwrap();
    assert_eq!(report.created, 1, "{report:?}");
    assert_eq!(world.body(X), "x one");
    nothing_lost(&world);
}

#[test]
fn the_paths_kept_for_a_note_are_the_latest_eight() {
    let (world, _) = y_in_the_place_of_x(&["Moved.md"]);
    let conn = world.folder.core.conn().unwrap();
    for at in 0..12 {
        state::note_moved_from(&conn, X, &format!("p{at}.md"), 1).unwrap();
    }
    state::note_moved_from(&conn, X, "p5.md", 1).unwrap();
    let paths = state::moved_from(&conn).unwrap()[X].paths.clone();
    let expected: Vec<String> = [4, 6, 7, 8, 9, 10, 11, 5]
        .iter()
        .map(|at| format!("p{at}.md"))
        .collect();
    assert_eq!(paths, expected);
}

#[test]
fn a_save_after_the_person_moved_the_moved_file_is_a_copy_and_the_other_note_keeps_its_file() {
    let (world, old) = y_in_the_place_of_x(&["Moved.md"]);
    std::fs::rename(world.path("Moved.md"), world.path("Mine.md")).unwrap();
    world.folder.scan().unwrap();
    world.save("Other.md", &old.replace("x one", "x one more"), false);
    let report = world.folder.scan().unwrap();
    assert_eq!(report.created, 1, "{report:?}");
    assert_eq!(world.body(X), "x one");
    assert_eq!(world.body(Y), "y one");
    world.settle();
    let files = world.files();
    assert_eq!(files.len(), 3, "{files:?}");
    assert!(world.read("Other.md").unwrap().contains("x one more"));
    nothing_lost(&world);
}

#[test]
fn a_scan_that_keeps_files_still_gives_the_other_note_a_file_beside_a_copy() {
    let (world, old) = y_in_the_place_of_x(&["Moved.md", "Final.md"]);
    world.save(
        "Other.md",
        &old.replace("marfa_version: 1", "marfa_version: 9")
            .replace("x one", "x newer"),
        false,
    );
    let report = world.folder.scan_keeping_files().unwrap();
    assert_eq!(report.created, 1, "{report:?}");
    world.settle();
    let files = world.files();
    assert_eq!(files.len(), 3, "{files:?}");
    let again = files
        .iter()
        .find(|(_, id)| id == Y)
        .map(|(name, _)| name.clone())
        .expect("the other note has its file again");
    assert_ne!(again, "Other.md");
    y_has_its_file(&world, &again);
    nothing_lost(&world);
}

#[test]
fn two_notes_that_swap_names_through_new_files_swap_and_make_no_copy() {
    let world = World::of(&[(X, "A.md", "x one"), (Y, "B.md", "y one")]);
    let (a, b) = (world.read("A.md").unwrap(), world.read("B.md").unwrap());
    world.save("A.md", &b, true);
    world.save("B.md", &a, true);
    let report = world.folder.scan().unwrap();
    assert_eq!((report.created, report.missing), (0, 0), "{report:?}");
    world.settle();
    assert_eq!(
        world.files(),
        [
            ("A.md".to_string(), Y.to_string()),
            ("B.md".to_string(), X.to_string())
        ]
    );
    assert_eq!(world.body(X), "x one");
    assert_eq!(world.body(Y), "y one");
    nothing_lost(&world);
}

#[test]
fn an_old_buffer_of_a_note_the_bin_took_is_a_copy_and_the_other_note_keeps_its_text() {
    for atomic in [false, true] {
        let (world, old) = y_in_the_place_of_x(&["Moved.md"]);
        world.state_elsewhere(X, "trashed");
        assert_eq!(world.state_held(X), ItemState::Trashed);
        world.save("Other.md", &old.replace("x one", "x one more"), atomic);
        let report = world.folder.scan().unwrap();
        assert_eq!(report.created, 1, "{atomic}: {report:?}");
        assert_eq!(world.body(Y), "y one", "{atomic}");
        world.settle();
        let files = world.files();
        let again = files
            .iter()
            .find(|(_, id)| id == Y)
            .map(|(name, _)| name.clone())
            .expect("the other note has its file again");
        assert_ne!(again, "Other.md");
        y_has_its_file(&world, &again);
        assert!(world.read("Other.md").unwrap().contains("x one more"));
        assert_eq!(world.state(Y), ItemState::Active);
        assert_eq!(world.deletes(), 0);
    }
}

/// A stop between the two steps that give the other note its file beside the save and let go of its old path.
#[cfg(debug_assertions)]
fn stopped_between_the_steps(world: World) -> World {
    {
        let _stop = crate::fault::fail_on_this_thread("crash-replaced-note-between-steps");
        let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            world.folder.scan().unwrap();
        }));
        assert!(stopped.is_err(), "the scan was not stopped");
    }
    let World { dir, folder, .. } = world;
    drop(folder);
    let folder = Folder::open(dir.path(), None).unwrap();
    World {
        dir,
        folder,
        edge_version: 9,
    }
}

#[cfg(debug_assertions)]
#[test]
fn a_stop_while_the_other_note_is_given_a_file_beside_a_copy_leaves_it_a_file() {
    let (world, old) = y_in_the_place_of_x(&["Moved.md", "Final.md"]);
    world.save(
        "Other.md",
        &old.replace("marfa_version: 1", "marfa_version: 9")
            .replace("x one", "x newer"),
        false,
    );
    let world = stopped_between_the_steps(world);
    let report = world.folder.scan().unwrap();
    assert_eq!((report.missing, report.deleted), (0, 0), "{report:?}");
    world.settle();
    let files = world.files();
    let again = files
        .iter()
        .find(|(_, id)| id == Y)
        .map(|(name, _)| name.clone())
        .expect("the other note kept its file through the stop");
    assert_ne!(again, "Other.md");
    y_has_its_file(&world, &again);
    assert!(world.read("Other.md").unwrap().contains("x newer"));
    nothing_lost(&world);
}

#[cfg(debug_assertions)]
#[test]
fn a_stop_while_the_other_note_is_given_a_file_beside_a_held_save_leaves_it_a_file() {
    let (world, old) = y_in_the_place_of_x(&["Moved.md", "Final.md"]);
    let edited = world.read("Final.md").unwrap().replace("x one", "x edit");
    std::fs::write(world.path("Final.md"), edited).unwrap();
    world.save("Other.md", &old.replace("x one", "x stale"), false);
    let world = stopped_between_the_steps(world);
    let report = world.folder.scan().unwrap();
    assert_eq!((report.missing, report.deleted), (0, 0), "{report:?}");
    world.settle();
    let files = world.files();
    let again = files
        .iter()
        .find(|(_, id)| id == Y)
        .map(|(name, _)| name.clone())
        .expect("the other note kept its file through the stop");
    assert_ne!(again, "Other.md");
    y_has_its_file(&world, &again);
    assert!(world.read("Other.md").unwrap().contains("x stale"));
    nothing_lost(&world);
}

#[test]
fn a_second_old_buffer_held_where_the_other_note_waits_for_its_file_gives_it_a_numbered_file() {
    let (world, old) = y_in_the_place_of_x(&["Moved.md"]);
    world.save("Other.md", &old.replace("x one", "x one more"), false);
    world.folder.scan().unwrap();
    assert_eq!(
        world.files(),
        [("Moved.md".to_string(), X.to_string())],
        "the first old buffer was taken"
    );
    let edited = world
        .read("Moved.md")
        .unwrap()
        .replace("x one more", "x edit");
    std::fs::write(world.path("Moved.md"), edited).unwrap();
    world.save("Other.md", &old.replace("x one", "x stale"), false);
    world.folder.scan().unwrap();
    world.settle();
    let files = world.files();
    let again = files
        .iter()
        .find(|(_, id)| id == Y)
        .map(|(name, _)| name.clone())
        .expect("the other note has no file while the held save is at its path");
    assert_ne!(again, "Other.md");
    y_has_its_file(&world, &again);
    assert!(world.read("Other.md").unwrap().contains("x stale"));
    nothing_lost(&world);
}

#[test]
fn a_held_old_buffer_with_no_free_numbered_name_beside_it_keeps_the_save_and_the_other_note() {
    let mut world = World::under(
        json!({ "query": {}, "ignore": ["Other (*"] }),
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
    for n in 2..2 + super::placement::NUMBERS_TRIED {
        std::fs::write(world.path(&format!("Other ({n}).md")), "").unwrap();
    }
    world.save("Other.md", &old.replace("x one", "x stale"), false);
    world.folder.scan().unwrap();
    world.folder.scan().unwrap();
    let pulled = world.folder.pull().unwrap();
    assert!(world.read("Other.md").unwrap().contains("x stale"));
    let placed = world.folder.placement(Y).unwrap().unwrap();
    assert_eq!(super::placement::path_of(&placed), Some("Other.md"));
    assert!(
        pulled
            .flagged
            .iter()
            .any(|flagged| flagged.item.as_deref() == Some(Y) && flagged.flag == "unwritten"),
        "{:?}",
        pulled.flagged
    );
    assert_eq!(world.body(Y), "y one");
    assert_eq!(world.state(Y), ItemState::Active);
    assert_eq!(world.deletes(), 0);
}

#[test]
fn a_save_first_held_by_a_scan_that_keeps_files_still_gives_the_other_note_a_file() {
    let (world, old) = y_in_the_place_of_x(&["Moved.md", "Final.md"]);
    let edited = world.read("Final.md").unwrap().replace("x one", "x edit");
    std::fs::write(world.path("Final.md"), edited).unwrap();
    world.save("Other.md", &old.replace("x one", "x stale"), false);
    world.folder.scan_keeping_files().unwrap();
    assert_eq!(world.body(Y), "y one");
    world.folder.scan().unwrap();
    world.settle();
    let files = world.files();
    let again = files
        .iter()
        .find(|(_, id)| id == Y)
        .map(|(name, _)| name.clone())
        .expect("the other note has its file once a scan that writes files has met the held save");
    assert_ne!(again, "Other.md");
    y_has_its_file(&world, &again);
    assert!(world.read("Other.md").unwrap().contains("x stale"));
    std::fs::remove_file(world.path("Other.md")).unwrap();
    world.folder.scan().unwrap();
    let journaled = state::journaled(&world.folder.core.conn().unwrap()).unwrap();
    for row in journaled {
        super::test_support::past_the_grace(&world.folder, &row.path);
    }
    world.folder.scan().unwrap();
    world.settle();
    y_has_its_file(&world, &again);
    nothing_lost(&world);
}

/// `cp Other.md tmp.md; cp Y.md Other.md; mv tmp.md Y.md`: `Other.md` keeps its inode and takes the other note's text.
fn swapped_with_cp(world: &World) {
    let (other, y) = (world.path("Other.md"), world.path("Y.md"));
    let temp = world.path("tmp.md");
    std::fs::copy(&other, &temp).unwrap();
    std::fs::copy(&y, &other).unwrap();
    std::fs::rename(&temp, &y).unwrap();
}

fn traded_texts(world: &World) {
    assert_eq!(
        world.files(),
        [
            ("Other.md".to_string(), X.to_string()),
            ("Y.md".to_string(), Y.to_string())
        ]
    );
    assert_eq!(world.body(X), "y one");
    assert_eq!(world.body(Y), "x one");
}

#[test]
fn two_notes_swapped_with_cp_trade_texts_and_make_no_copy() {
    let world = two_notes();
    swapped_with_cp(&world);
    let report = world.folder.scan().unwrap();
    assert_eq!((report.created, report.missing), (0, 0), "{report:?}");
    world.settle();
    traded_texts(&world);
    nothing_lost(&world);
}

#[test]
fn two_notes_swapped_with_cp_offline_queue_no_copy_and_no_rename() {
    let world = two_notes();
    swapped_with_cp(&world);
    world.folder.scan().unwrap();
    let queued: Vec<String> = world
        .folder
        .core
        .queue()
        .unwrap()
        .iter()
        .map(|write| format!("{:?}", write.kind))
        .collect();
    assert!(
        queued
            .iter()
            .all(|kind| !kind.contains("CreateItem") && !kind.contains("UpdateEdge")),
        "{queued:?}"
    );
    assert_eq!(world.body(X), "y one");
    assert_eq!(world.body(Y), "x one");
    world.settle();
    traded_texts(&world);
    nothing_lost(&world);
}

#[test]
fn a_copy_over_another_notes_file_is_a_copy_when_the_named_notes_file_lost_its_id_line() {
    let world = two_notes();
    let x_file = world.read("Other.md").unwrap();
    let stripped: String = x_file
        .lines()
        .filter(|line| !line.starts_with("marfa_id:"))
        .map(|line| format!("{line}\n"))
        .collect();
    std::fs::write(world.path("Other.md"), &stripped).unwrap();
    std::fs::write(world.path("Y.md"), &x_file).unwrap();
    world.folder.scan().unwrap();
    world.settle();
    assert_eq!(world.body(Y), "y one");
    nothing_lost(&world);
}

#[test]
fn an_old_buffer_saved_in_place_over_another_notes_file_while_its_own_file_lost_its_id_line_is_a_copy()
 {
    let world = two_notes();
    let x_file = world.read("Other.md").unwrap();
    let stripped: String = x_file
        .lines()
        .filter(|line| !line.starts_with("marfa_id:"))
        .map(|line| format!("{line}\n"))
        .collect();
    world.save("Other.md", &stripped, true);
    world.save("Y.md", &x_file.replace("x one", "x one more"), false);
    let report = world.folder.scan().unwrap();
    assert_eq!(report.created, 1, "{report:?}");
    no_edit_of_y(&world);
    world.settle();
    assert_eq!(world.body(Y), "y one");
    assert!(world.read("Y.md").unwrap().contains("x one more"));
    let again = world
        .files()
        .into_iter()
        .find(|(_, id)| id == Y)
        .map(|(name, _)| name)
        .expect("the other note has its file again");
    y_has_its_file(&world, &again);
    assert_eq!(world.deletes(), 0);
}

#[test]
fn an_old_buffer_saved_in_place_over_a_hard_linked_notes_file_while_its_own_file_lost_its_id_line_is_a_copy()
 {
    let elsewhere = tempfile::tempdir().unwrap();
    let world = two_notes();
    std::fs::hard_link(world.path("Y.md"), elsewhere.path().join("Y.md")).unwrap();
    world.settle();
    let x_file = world.read("Other.md").unwrap();
    let stripped: String = x_file
        .lines()
        .filter(|line| !line.starts_with("marfa_id:"))
        .map(|line| format!("{line}\n"))
        .collect();
    world.save("Other.md", &stripped, true);
    world.save("Y.md", &x_file.replace("x one", "x one more"), false);
    let report = world.folder.scan().unwrap();
    assert_eq!(report.created, 1, "{report:?}");
    no_edit_of_y(&world);
    world.settle();
    assert_eq!(world.body(Y), "y one");
}

fn x_and_y_in_a_folder_of_active_notes() -> World {
    World::under(
        json!({ "query": { "state": ["active"] } }),
        &[(X, "Other.md", "x one"), (Y, "Y.md", "y one")],
    )
}

/// Another client changes X so it leaves the folder, a pull removes its file, and the server places Y at X's old path.
fn y_in_the_place_of_x_that_left() -> (World, String) {
    let mut world = x_and_y_in_a_folder_of_active_notes();
    let old = world.read("Other.md").unwrap();
    world.state_elsewhere(X, "archived");
    world.place(Y, "Other.md");
    assert_eq!(
        world.files(),
        [("Other.md".to_string(), Y.to_string())],
        "X left the directory"
    );
    (world, old)
}

fn set_aside_beside_y(world: &World, saved: &str) {
    assert_eq!(world.body(Y), "y one");
    assert_eq!(world.body(X), "x one");
    assert_eq!(world.state(X), ItemState::Archived);
    assert_eq!(world.state(Y), ItemState::Active);
    assert_eq!(world.deletes(), 0);
    let files = world.files();
    let again = files
        .iter()
        .find(|(_, id)| id == Y)
        .map(|(name, _)| name.clone())
        .expect("the other note has its file again");
    assert_ne!(again, "Other.md");
    y_has_its_file(world, &again);
    assert!(world.read("Other.md").unwrap().contains(saved), "{files:?}");
}

#[test]
fn an_old_buffer_of_a_note_that_left_the_folder_is_a_copy_and_the_other_note_keeps_its_text() {
    for atomic in [false, true] {
        let (world, old) = y_in_the_place_of_x_that_left();
        world.save("Other.md", &old.replace("x one", "x one more"), atomic);
        let report = world.folder.scan().unwrap();
        assert_eq!(report.created, 1, "{atomic}: {report:?}");
        assert_eq!(world.body(Y), "y one", "{atomic}");
        world.settle();
        set_aside_beside_y(&world, "x one more");
    }
}

#[test]
fn an_old_buffer_of_a_note_that_left_saved_again_before_a_pull_stays_the_copys_file() {
    let (world, old) = y_in_the_place_of_x_that_left();
    world.save("Other.md", &old, false);
    assert_eq!(world.folder.scan().unwrap().created, 1);
    let bound_at_other = || {
        let conn = world.folder.core.conn().unwrap();
        state::every_bound(&conn)
            .unwrap()
            .into_iter()
            .find(|bound| bound.path == "Other.md")
            .map(|bound| bound.item_id)
    };
    let copy = bound_at_other().unwrap();
    assert_ne!(copy, X);
    world.save("Other.md", &old, true);
    let report = world.folder.scan().unwrap();
    assert_eq!((report.created, report.updated), (0, 0), "{report:?}");
    assert_eq!(bound_at_other(), Some(copy));
    world.settle();
    set_aside_beside_y(&world, "x one");
}

#[test]
fn an_old_buffer_saved_over_another_notes_file_before_or_after_its_note_left_is_a_copy() {
    for caught_up in [false, true] {
        for atomic in [false, true] {
            let world = x_and_y_in_a_folder_of_active_notes();
            let old = world.read("Other.md").unwrap();
            let saved = old.replace("x one", "x one more");
            if caught_up {
                world.state_elsewhere(X, "archived");
                assert!(world.read("Other.md").is_none(), "X left the directory");
            }
            world.save("Y.md", &saved, atomic);
            let report = world.folder.scan().unwrap();
            assert_eq!(report.created, 1, "{caught_up} {atomic}: {report:?}");
            assert_eq!(world.body(Y), "y one", "{caught_up} {atomic}");
            if !caught_up {
                world.state_elsewhere(X, "archived");
            }
            world.settle();
            assert_eq!(world.body(Y), "y one", "{caught_up} {atomic}");
            assert_eq!(world.state(X), ItemState::Archived);
            assert!(world.read("Other.md").is_none(), "{caught_up} {atomic}");
            assert!(world.read("Y.md").unwrap().contains("x one more"));
            let again = world
                .files()
                .into_iter()
                .find(|(_, id)| id == Y)
                .map(|(name, _)| name)
                .expect("the other note has its file again");
            assert_ne!(again, "Y.md");
            y_has_its_file(&world, &again);
            assert_eq!(world.deletes(), 0);
        }
    }
}

#[test]
fn a_save_of_the_other_notes_own_file_after_a_note_left_is_its_edit() {
    let (world, _) = y_in_the_place_of_x_that_left();
    let own = world.read("Other.md").unwrap().replace("y one", "y two");
    world.save("Other.md", &own, false);
    let report = world.folder.scan().unwrap();
    assert_eq!((report.created, report.updated), (0, 1), "{report:?}");
    assert_eq!(world.body(Y), "y two");
    world.settle();
    assert_eq!(world.files(), [("Other.md".to_string(), Y.to_string())]);
}

#[cfg(debug_assertions)]
#[test]
fn a_stop_while_an_old_buffer_of_a_note_that_left_is_set_aside_sends_nothing_for_the_other_note() {
    let (world, old) = y_in_the_place_of_x_that_left();
    world.save("Other.md", &old.replace("x one", "x one more"), false);
    let world = stopped_between_the_steps(world);
    let report = world.folder.scan().unwrap();
    assert_eq!((report.missing, report.deleted), (0, 0), "{report:?}");
    world.settle();
    assert!(
        world.folder.core.queue().unwrap().iter().all(|write| {
            write.item_id.as_deref() != Some(Y) || write.kind != crate::model::WriteKind::UpdateItem
        }),
        "an edit of the other note was queued"
    );
    set_aside_beside_y(&world, "x one more");
}

#[test]
fn a_file_of_a_note_another_directory_of_the_folder_holds_saved_over_a_notes_file_is_a_copy() {
    for atomic in [false, true] {
        let (_, _registry) = registry::tests::own_registry();
        let elsewhere = two_notes();
        let here = World::of(&[(Y, "Y.md", "y one")]);
        assert_eq!(
            registry::Registry::located()
                .unwrap()
                .folders()
                .unwrap()
                .len(),
            2,
            "both directories are listed"
        );
        let theirs = elsewhere.read("Other.md").unwrap();
        here.save("Y.md", &theirs.replace("x one", "x one more"), atomic);
        let report = here.folder.scan().unwrap();
        assert_eq!(report.created, 1, "{atomic}: {report:?}");
        assert_eq!(here.body(Y), "y one", "{atomic}");
        here.settle();
        assert_eq!(here.body(Y), "y one", "{atomic}");
        assert!(here.read("Y.md").unwrap().contains("x one more"));
        let again = here
            .files()
            .into_iter()
            .find(|(_, id)| id == Y)
            .map(|(name, _)| name)
            .expect("the other note has its file again");
        assert_ne!(again, "Y.md");
        y_has_its_file(&here, &again);
        assert_eq!(here.deletes(), 0);
        assert!(!elsewhere.read("Other.md").unwrap().contains("x one more"));
        assert_eq!(elsewhere.body(X), "x one");
    }
}

fn bound_at(world: &World, path: &str) -> Option<String> {
    state::bound_at(&world.folder.core.conn().unwrap(), path)
        .unwrap()
        .map(|bound| bound.item_id)
}

fn no_edit_of_y(world: &World) {
    assert_eq!(world.body(Y), "y one");
    assert!(
        world.folder.core.queue().unwrap().iter().all(|write| {
            write.item_id.as_deref() != Some(Y) || write.kind != crate::model::WriteKind::UpdateItem
        }),
        "an edit of the other note was queued"
    );
}

#[test]
fn a_copy_the_server_took_before_a_pull_wrote_its_id_is_made_once() {
    for binned in [false, true] {
        for atomic in [false, true] {
            let (world, old) = if binned {
                let (world, old) = y_in_the_place_of_x(&["Moved.md"]);
                world.state_elsewhere(X, "trashed");
                (world, old)
            } else {
                y_in_the_place_of_x_that_left()
            };
            let saved = old.replace("x one", "x one more");
            world.save("Other.md", &saved, atomic);
            assert_eq!(world.folder.scan().unwrap().created, 1, "{binned} {atomic}");
            let copy = super::test_support::landed(&world.folder, "Other.md");
            assert!(
                world.read("Other.md").unwrap().contains(X),
                "the witness: the copy's file still names {X}"
            );
            for again in [false, true] {
                if again {
                    world.save("Other.md", &saved, atomic);
                }
                let report = world.folder.scan().unwrap();
                assert_eq!(
                    (report.created, report.updated),
                    (0, 0),
                    "{binned} {atomic} {again}: {report:?}"
                );
                assert_eq!(bound_at(&world, "Other.md").as_deref(), Some(copy.as_str()));
            }
            no_edit_of_y(&world);
            world.settle();
            assert_eq!(bound_at(&world, "Other.md").as_deref(), Some(copy.as_str()));
            assert!(world.read("Other.md").unwrap().contains(&copy));
            let bound = state::bound_at(&world.folder.core.conn().unwrap(), "Other.md")
                .unwrap()
                .unwrap();
            assert!(
                !bound.bases.still_names(X),
                "{binned} {atomic}: the copy's file is still taken as naming {X} once it names the copy"
            );
            let again = world
                .files()
                .into_iter()
                .find(|(_, id)| id == Y)
                .map(|(name, _)| name)
                .expect("the other note has its file again");
            y_has_its_file(&world, &again);
            assert_eq!(world.deletes(), 0);
        }
    }
}

#[test]
fn an_edit_of_a_copy_the_server_took_before_a_pull_wrote_its_id_is_the_copys_edit() {
    for binned in [false, true] {
        let (world, old) = if binned {
            let (world, old) = y_in_the_place_of_x(&["Moved.md"]);
            world.state_elsewhere(X, "trashed");
            (world, old)
        } else {
            y_in_the_place_of_x_that_left()
        };
        world.save("Other.md", &old.replace("x one", "x one more"), false);
        assert_eq!(world.folder.scan().unwrap().created, 1, "{binned}");
        let copy = super::test_support::landed(&world.folder, "Other.md");
        world
            .folder
            .core
            .conn()
            .unwrap()
            .execute("DELETE FROM queue", [])
            .unwrap();
        let text = world.read("Other.md").unwrap();
        assert!(
            text.contains(X),
            "the witness: the copy's file still names {X}"
        );
        world.save("Other.md", &text.replace("x one more", "x edited"), false);
        let report = world.folder.scan().unwrap();
        assert_eq!(
            (report.created, report.updated),
            (0, 1),
            "{binned}: {report:?}"
        );
        assert_eq!(bound_at(&world, "Other.md").as_deref(), Some(copy.as_str()));
        assert!(world.body(&copy).contains("x edited"), "{binned}");
        let bound = state::bound_at(&world.folder.core.conn().unwrap(), "Other.md")
            .unwrap()
            .unwrap();
        assert!(bound.held.is_none(), "{binned}: {:?}", bound.held);
        no_edit_of_y(&world);
        assert_eq!(world.deletes(), 0);
    }
}

/// The world's device opened again, reaching `server` if there is one.
fn reopened(world: World, server: Option<&crate::scripted::Scripted>) -> World {
    let World {
        dir,
        folder,
        edge_version,
    } = world;
    drop(folder);
    let folder = Folder::open(
        dir.path(),
        server.map(|server| crate::Server {
            url: server.url(),
            key: "fixture".into(),
        }),
    )
    .unwrap();
    World {
        dir,
        folder,
        edge_version,
    }
}

fn narrow(world: &World) {
    meta_set(
        &world.folder.core.conn().unwrap(),
        store::META_SLICE_QUERY,
        r#"{"states":["active"]}"#,
    )
    .unwrap();
}

/// A server that shows X as `state`, or shows no X when `state` is none.
fn server_showing_x(state: Option<&str>) -> crate::scripted::Scripted {
    use crate::scripted::{certified, json};
    let answer = match state {
        Some(state) => json!({
            "listed": [true],
            "data": [{
                "id": X, "type": "core.note", "state": state, "tier": "library",
                "properties": { "title": "Other", "body": "x one" },
                "version": 3, "schema_version": 1, "source": "test",
                "occurred_at": "2026-01-01T00:00:00Z",
                "created_at": "2026-01-01T00:00:00Z",
                "updated_at": "2026-03-01T00:00:00Z", "last_activity_at": "2026-03-01T00:00:00Z"
            }],
            "metadata": [{ "item_id": X, "tags": [] }]
        }),
        None => json!({ "data": [], "metadata": [], "listed": [] }),
    };
    let server = crate::scripted::Scripted::start();
    server.on(
        "/items/bulk-get",
        vec![certified(json(200, &answer.to_string())); 4],
    );
    server
}

fn reads(server: &crate::scripted::Scripted) -> Vec<String> {
    server
        .seen("/items/bulk-get")
        .into_iter()
        .map(|seen| String::from_utf8(seen.body).unwrap())
        .collect()
}

/// Y keeps its text, is no longer bound at `path`, and nothing of it is put in the bin.
fn y_kept(world: &World, path: &str) {
    no_edit_of_y(world);
    assert_eq!(world.state(Y), ItemState::Active);
    assert_eq!(world.deletes(), 0);
    assert_ne!(bound_at(world, path).as_deref(), Some(Y));
}

/// Once settled, Y also has a file of its own away from `path`.
fn y_kept_beside(world: &World, path: &str) {
    y_kept(world, path);
    let own: Vec<String> = world
        .files()
        .into_iter()
        .filter(|(_, id)| id == Y)
        .map(|(name, _)| name)
        .collect();
    assert_eq!(own.len(), 1, "{:?}", world.files());
    assert_ne!(own[0], path);
    y_has_its_file(world, &own[0]);
    assert_eq!(bound_at(world, &own[0]).as_deref(), Some(Y));
}

/// The save at `path` is a new item, neither X nor Y.
fn a_copy_at(world: &World, path: &str) -> String {
    let copy = bound_at(world, path).expect("the save's file is bound");
    assert!(copy != X && copy != Y, "{copy}");
    copy
}

/// X left the folder and a narrowed store let go of it; the device is opened again reaching `server`.
fn narrowed_without_x(server: &crate::scripted::Scripted) -> (World, String) {
    let (world, old) = y_in_the_place_of_x_that_left();
    narrow(&world);
    store::forget_item(&world.folder.core.conn().unwrap(), X).unwrap();
    let world = reopened(world, Some(server));
    assert!(
        world.folder.core.get(X).unwrap().is_none(),
        "the device does not hold X"
    );
    (world, old)
}

#[test]
fn on_a_narrowed_store_an_old_buffer_of_a_note_it_lacks_is_a_copy_and_the_server_is_not_asked() {
    for shown in [None, Some("archived"), Some("active")] {
        for atomic in [false, true] {
            let server = server_showing_x(shown);
            let (world, old) = narrowed_without_x(&server);
            world.save("Other.md", &old.replace("x one", "x one more"), atomic);
            let report = world.folder.scan().unwrap();
            assert_eq!(
                (report.created, report.updated),
                (1, 0),
                "{shown:?} {atomic}: {report:?}"
            );
            assert_eq!(reads(&server), Vec::<String>::new(), "{shown:?} {atomic}");
            a_copy_at(&world, "Other.md");
            y_kept(&world, "Other.md");
            assert!(world.folder.core.get(X).unwrap().is_none());
            let world = reopened(world, None);
            world.settle();
            y_kept_beside(&world, "Other.md");
            assert!(world.read("Other.md").unwrap().contains("x one more"));
        }
    }
}

#[test]
fn an_old_buffer_of_a_note_held_outside_the_folder_is_a_copy_on_a_full_or_narrowed_store() {
    for narrowed in [false, true] {
        for atomic in [false, true] {
            let (world, old) = y_in_the_place_of_x_that_left();
            let server = server_showing_x(Some("archived"));
            let world = if narrowed {
                narrow(&world);
                store::pin(&world.folder.core.conn().unwrap(), X).unwrap();
                reopened(world, Some(&server))
            } else {
                world
            };
            assert!(world.folder.core.get(X).unwrap().is_some(), "X is held");
            world.save("Other.md", &old.replace("x one", "x one more"), atomic);
            let report = world.folder.scan().unwrap();
            assert_eq!(report.created, 1, "{narrowed} {atomic}: {report:?}");
            assert!(reads(&server).is_empty());
            a_copy_at(&world, "Other.md");
            y_kept(&world, "Other.md");
            let world = reopened(world, None);
            world.settle();
            y_kept_beside(&world, "Other.md");
            assert_eq!(world.state(X), ItemState::Archived);
            assert_eq!(world.body(X), "x one");
        }
    }
}

#[test]
fn a_file_naming_a_note_the_device_never_held_saved_over_a_notes_file_is_a_copy() {
    const UNKNOWN: &str = "01a00000-0000-7000-8000-0000000000d9";
    for narrowed in [false, true] {
        for atomic in [false, true] {
            let world = two_notes();
            let server = server_showing_x(None);
            let world = if narrowed {
                narrow(&world);
                reopened(world, Some(&server))
            } else {
                world
            };
            let text = world
                .read("Y.md")
                .unwrap()
                .replace(Y, UNKNOWN)
                .replace("y one", "from elsewhere");
            world.save("Y.md", &text, atomic);
            let report = world.folder.scan().unwrap();
            assert_eq!(report.created, 1, "{narrowed} {atomic}: {report:?}");
            assert!(reads(&server).is_empty());
            a_copy_at(&world, "Y.md");
            y_kept(&world, "Y.md");
            let world = reopened(world, None);
            world.settle();
            y_kept_beside(&world, "Y.md");
            assert!(world.read("Y.md").unwrap().contains("from elsewhere"));
        }
    }
}

#[test]
fn a_malformed_id_line_over_a_notes_file_is_a_copy_and_is_not_read_while_a_well_formed_one_is() {
    for atomic in [false, true] {
        let server = server_showing_x(Some("archived"));
        let (world, old) = narrowed_without_x(&server);
        let malformed = world
            .read("Other.md")
            .unwrap()
            .replace(Y, "not an id")
            .replace("y one", "a stranger's text");
        world.save("Other.md", &malformed, atomic);
        std::fs::write(world.path("Back.md"), &old).unwrap();
        let report = world.folder.scan().unwrap();
        let read = reads(&server);
        assert_eq!(read.len(), 1, "{atomic}: {read:?}");
        assert!(
            read[0].contains(X) && !read[0].contains("not an id"),
            "{read:?}"
        );
        assert!(report.created >= 1, "{atomic}: {report:?}");
        a_copy_at(&world, "Other.md");
        y_kept(&world, "Other.md");
        let world = reopened(world, None);
        world.settle();
        y_kept_beside(&world, "Other.md");
        assert!(
            world
                .read("Other.md")
                .unwrap()
                .contains("a stranger's text")
        );
    }
}

#[test]
fn a_file_of_a_note_another_folder_holds_saved_over_a_notes_file_is_taken_only_by_a_note_of_this_folder()
 {
    for member in [false, true] {
        for atomic in [false, true] {
            let (_, _registry) = registry::tests::own_registry();
            let elsewhere = World::in_folder(
                "01a00000-0000-7000-8000-000000000002",
                json!({ "query": {} }),
                &[(X, "Other.md", "x one")],
            );
            let here = World::under(
                json!({ "query": { "state": ["active"] } }),
                &[(Y, "Y.md", "y one")],
            );
            {
                let conn = here.folder.core.conn().unwrap();
                let catalog = crate::catalog::load(&conn).unwrap();
                let mut item = store::testing::note(X, "Other", "x one", "2026-01-01T00:00:00Z");
                item.version = 1;
                if !member {
                    item.state = "archived".into();
                }
                crate::reach::set_listed(&conn, X, true).unwrap();
                store::testing::put_event_item(&conn, &item, None, &catalog).unwrap();
            }
            let theirs = elsewhere.read("Other.md").unwrap();
            // A member's file showing X's text is judged X's in the scan that holds it.
            let saved = match member {
                true => theirs,
                false => theirs.replace("x one", "x one more"),
            };
            here.save("Y.md", &saved, atomic);
            let report = here.folder.scan().unwrap();
            if member {
                assert_eq!(bound_at(&here, "Y.md").as_deref(), Some(X), "{report:?}");
            } else {
                assert_eq!(report.created, 1, "{atomic}: {report:?}");
                a_copy_at(&here, "Y.md");
            }
            y_kept(&here, "Y.md");
            here.settle();
            y_kept_beside(&here, "Y.md");
            assert_eq!(elsewhere.body(X), "x one");
        }
    }
}

/// X, which left, is back in the folder as the device holds it, and no pull has written its file here yet.
fn x_back_with_no_file_here() -> (World, String) {
    let (world, old) = y_in_the_place_of_x_that_left();
    // As a drain leaves it: judging waits while a write of X is unsent.
    world
        .folder
        .core
        .conn()
        .unwrap()
        .execute("DELETE FROM queue", [])
        .unwrap();
    world.serve_state(X, "active");
    assert!(world.read("Other.md").unwrap().contains(Y));
    assert_eq!(world.files(), [("Other.md".to_string(), Y.to_string())]);
    (world, old)
}

#[test]
fn an_old_buffer_of_a_note_the_folder_holds_with_no_file_here_is_its_and_the_other_note_keeps_its_file()
 {
    for atomic in [false, true] {
        let (world, old) = x_back_with_no_file_here();
        // Showing X's text, so the scan that holds it also judges it X's.
        world.save("Other.md", &old, atomic);
        let report = world.folder.scan().unwrap();
        assert_eq!(
            bound_at(&world, "Other.md").as_deref(),
            Some(X),
            "{atomic}: {report:?}"
        );
        assert_eq!((report.missing, report.deleted), (0, 0), "{report:?}");
        assert!(
            state::journaled(&world.folder.core.conn().unwrap())
                .unwrap()
                .is_empty(),
            "{atomic}: the other note's file is counted missing"
        );
        y_kept(&world, "Other.md");
        world.settle();
        y_kept_beside(&world, "Other.md");
        assert_eq!(world.state(X), ItemState::Active);
    }
}

#[test]
fn an_old_buffer_that_loses_its_notes_contest_at_another_notes_path_is_a_copy() {
    let (world, old) = x_back_with_no_file_here();
    std::fs::write(world.path("Back.md"), &old).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    world.save("Other.md", &old.replace("x one", "x one more"), true);
    let report = world.folder.scan().unwrap();
    assert_eq!(
        bound_at(&world, "Back.md").as_deref(),
        Some(X),
        "{report:?}"
    );
    a_copy_at(&world, "Other.md");
    y_kept(&world, "Other.md");
    world.settle();
    y_kept_beside(&world, "Other.md");
}

#[test]
fn a_refused_copy_of_an_old_buffer_is_made_once_and_sends_nothing_for_the_other_note() {
    let (world, old) = y_in_the_place_of_x_that_left();
    world.save("Other.md", &old.replace("x one", "x one more"), false);
    assert_eq!(world.folder.scan().unwrap().created, 1);
    let copy = a_copy_at(&world, "Other.md");
    let create = world
        .folder
        .core
        .queue()
        .unwrap()
        .into_iter()
        .find(|write| {
            write.kind == crate::model::WriteKind::CreateItem
                && write.item_id.as_deref() == Some(copy.as_str())
        })
        .unwrap();
    store::record_refusal(
        &world.folder.core.conn().unwrap(),
        &create,
        "validation_error",
        None,
        false,
    )
    .unwrap();
    world.folder.settle_answers().unwrap();
    assert!(
        world.folder.core.get(&copy).unwrap().is_none(),
        "the refusal took the copy back"
    );
    for _ in 0..3 {
        let report = world.folder.scan().unwrap();
        assert_eq!((report.created, report.updated), (0, 0), "{report:?}");
    }
    y_kept(&world, "Other.md");
    assert!(world.read("Other.md").unwrap().contains("x one more"));
}

#[test]
fn a_copy_of_an_old_buffer_stays_one_copy_when_its_note_joins_the_folder_again() {
    let (world, old) = y_in_the_place_of_x_that_left();
    world.save("Other.md", &old.replace("x one", "x one more"), true);
    assert_eq!(world.folder.scan().unwrap().created, 1);
    let copy = a_copy_at(&world, "Other.md");
    world.serve_state(X, "active");
    let mut created = 0;
    for _ in 0..3 {
        created += world.folder.scan().unwrap().created;
        world.folder.pull().unwrap();
    }
    assert_eq!(created, 0);
    assert_eq!(bound_at(&world, "Other.md").as_deref(), Some(copy.as_str()));
    let x_file = world
        .files()
        .into_iter()
        .find(|(_, id)| id == X)
        .map(|(name, _)| name)
        .expect("X has its file again");
    assert!(world.read(&x_file).unwrap().contains("x one"));
    assert_eq!(world.body(X), "x one");
    y_kept_beside(&world, "Other.md");
}

#[cfg(debug_assertions)]
#[test]
fn a_stop_after_judging_takes_an_old_buffer_as_its_notes_gives_the_other_note_its_file_on_the_next_pass()
 {
    for atomic in [false, true] {
        let (world, old) = x_back_with_no_file_here();
        // Showing X's text, so the scan that holds it also judges it X's.
        world.save("Other.md", &old, atomic);
        let world = {
            let _stop = crate::fault::fail_on_this_thread("crash-judged-before-beside");
            let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                world.folder.scan().unwrap();
            }));
            assert!(stopped.is_err(), "{atomic}: the scan was not stopped");
            reopened(world, None)
        };
        let bound = state::bound_at(&world.folder.core.conn().unwrap(), "Other.md")
            .unwrap()
            .unwrap();
        assert_eq!(
            (bound.item_id.as_str(), bound.held.as_ref()),
            (X, None),
            "{atomic}: the witness: judging took the file as X's before the stop"
        );
        assert_eq!(bound.writes.beside.as_deref(), Some(Y), "{atomic}");
        let report = world.folder.scan().unwrap();
        assert_eq!((report.missing, report.deleted), (0, 0), "{report:?}");
        y_kept(&world, "Other.md");
        world.settle();
        y_kept_beside(&world, "Other.md");
        assert_eq!(bound_at(&world, "Other.md").as_deref(), Some(X));
    }
}

/// A server that holds no earlier version of X.
fn no_history_of_x() -> crate::scripted::Scripted {
    let server = crate::scripted::Scripted::start();
    server.on(
        &format!("/items/{X}/versions"),
        vec![crate::scripted::certified(crate::scripted::json(
            200,
            &json!({ "data": [], "next_cursor": null }).to_string(),
        ))],
    );
    server
}

#[test]
fn an_old_buffer_of_a_note_held_with_no_file_here_judged_a_copy_goes_to_a_free_name_and_the_other_note_keeps_its_path()
 {
    for atomic in [false, true] {
        let server = no_history_of_x();
        let (world, old) = x_back_with_no_file_here();
        let world = reopened(world, Some(&server));
        world.save("Other.md", &old.replace("x one", "x one more"), atomic);
        world.folder.scan().unwrap();
        assert_eq!(bound_at(&world, "Other.md").as_deref(), Some(X), "{atomic}");
        y_kept(&world, "Other.md");
        world
            .folder
            .judge_held(true, &mut Vec::new(), &mut super::judge::Judging::default())
            .unwrap();
        a_copy_at(&world, "Other.md");
        let world = reopened(world, None);
        let copy = super::test_support::landed(&world.folder, "Other.md");
        // As a push does between the copy's answer and its pull.
        world.folder.add_copy_edges(&mut Vec::new()).unwrap();
        world.folder.place_landed_copies().unwrap();
        world.settle();
        no_edit_of_y(&world);
        assert_eq!(world.deletes(), 0, "{atomic}");
        assert_eq!(bound_at(&world, "Other.md").as_deref(), Some(Y), "{atomic}");
        y_has_its_file(&world, "Other.md");
        let theirs: Vec<String> = world
            .files()
            .into_iter()
            .filter(|(_, id)| *id == copy)
            .map(|(name, _)| name)
            .collect();
        assert_eq!(theirs.len(), 1, "{atomic}: {:?}", world.files());
        assert_ne!(theirs[0], "Other.md");
        assert!(world.read(&theirs[0]).unwrap().contains("x one more"));
        assert_eq!(world.body(X), "x one");
    }
}

#[test]
fn an_old_buffer_saved_over_another_notes_file_while_its_own_file_is_gone_is_its_own_notes_file() {
    for atomic in [false, true] {
        let world = two_notes();
        let old = world.read("Other.md").unwrap();
        std::fs::remove_file(world.path("Other.md")).unwrap();
        world.save("Y.md", &old.replace("x one", "x one more"), atomic);
        let report = world.folder.scan().unwrap();
        assert_eq!(
            (report.missing, report.deleted),
            (0, 0),
            "{atomic}: {report:?}"
        );
        assert_eq!(bound_at(&world, "Y.md").as_deref(), Some(X), "{atomic}");
        y_kept(&world, "Y.md");
        world.settle();
        assert_eq!(world.state(X), ItemState::Active);
        assert_eq!(world.body(X), "x one more");
        y_kept_beside(&world, "Y.md");
    }
}
