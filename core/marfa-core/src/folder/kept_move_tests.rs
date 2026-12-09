//! A restore found after a file is bound to a conflicted copy: the original's kept placement writes, withdrawn before a pull places it.

use serde_json::json;

use super::placement::PLACEMENT_EDGE;
use super::test_support::folder_with;
use super::*;
use crate::EdgeEdit;
use crate::model::{BlockedReason, Verdict, WriteKind};
use crate::store::{self, meta_set};

const ORIGINAL: &str = "01a00000-0000-7000-8000-0000000000c1";
const ORIGINAL_EDGE: &str = "01a00000-0000-7000-8000-0000000000e1";
const OTHER: &str = "01a00000-0000-7000-8000-0000000000c2";
const OTHER_EDGE: &str = "01a00000-0000-7000-8000-0000000000e2";

/// Each Markdown file in the directory, with the item its version line names.
fn files(dir: &std::path::Path) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|entry| {
            let name = entry.unwrap().file_name().into_string().unwrap();
            name.ends_with(".md").then(|| {
                let text = std::fs::read_to_string(dir.join(&name)).unwrap();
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

fn at(path: &str, id: &str) -> (String, String) {
    (path.to_string(), id.to_string())
}

fn kept(folder: &Folder, item: &str) -> Vec<String> {
    store::queued_writes(&folder.core.conn().unwrap())
        .unwrap()
        .into_iter()
        .filter(|row| {
            row.item_id.as_deref() == Some(item)
                && row.blocked_reason() == Some(BlockedReason::ServerRestored)
        })
        .map(|row| row.id)
        .collect()
}

/// Two notes pulled into a folder: the original at `Lost.md`, placed before the other note at `Mine.md`.
fn pulled() -> (tempfile::TempDir, Folder) {
    let (dir, folder) = folder_with(
        "01a00000-0000-7000-8000-000000000001",
        json!({ "query": {} }),
        None,
    );
    {
        let conn = folder.core.conn().unwrap();
        meta_set(&conn, store::META_EVENT_CURSOR, "10").unwrap();
        meta_set(&conn, crate::reach::FENCE, crate::scripted::FENCE).unwrap();
        meta_set(&conn, store::META_INSTANCE_ID, crate::scripted::INSTANCE).unwrap();
        meta_set(&conn, store::META_SLICE_TYPES, "[\"core.note\"]").unwrap();
        meta_set(&conn, store::META_SLICE_TIER, "library").unwrap();
        let catalog = crate::catalog::load(&conn).unwrap();
        for (id, title, edge, path, made) in [
            (
                ORIGINAL,
                "Lost",
                ORIGINAL_EDGE,
                "Lost.md",
                "2020-01-01T00:00:00Z",
            ),
            (OTHER, "Mine", OTHER_EDGE, "Mine.md", "2026-06-01T00:00:00Z"),
        ] {
            let mut item = store::testing::note(id, title, "body\n", "2026-01-01T00:00:00Z");
            item.version = 1;
            crate::reach::set_listed(&conn, id, true).unwrap();
            store::put_server_item(&conn, &item, None, &catalog).unwrap();
            let mut placed = store::testing::wire_edge(edge, id, &folder.folder, PLACEMENT_EDGE);
            placed.properties.insert("path".into(), json!(path));
            placed.created_at = made.into();
            store::put_server_edge(&conn, &placed).unwrap();
        }
    }
    folder.pull().unwrap();
    assert_eq!(
        files(dir.path()),
        [at("Lost.md", ORIGINAL), at("Mine.md", OTHER)]
    );
    (dir, folder)
}

fn bind_as_copy(folder: &Folder, path: &str, original: &str) {
    let conn = folder.core.conn().unwrap();
    let mut bound = state::bound_at(&conn, path).unwrap().unwrap();
    bound.bases.copy_of = Some(original.into());
    state::bind(&conn, &bound).unwrap();
}

/// This device's move of the original to `to`, kept blocked by a restore that lost it.
fn kept_move(folder: &Folder, to: &str) {
    folder
        .core
        .update_edge(
            ORIGINAL_EDGE,
            &EdgeEdit {
                properties: json!({ "path": to }).as_object().unwrap().clone(),
                base_version: Some(1),
                ..Default::default()
            },
        )
        .unwrap();
    store::block_unanswered(&folder.core.conn().unwrap(), BlockedReason::ServerRestored).unwrap();
    assert_eq!(kept(folder, ORIGINAL).len(), 1);
}

/// The person's file at `Mine.md` is bound to a copy of the original, whose own file is gone from the directory, and this device's lost move of the original to `Mine.md` is kept.
fn copied_and_kept() -> (tempfile::TempDir, Folder) {
    let (dir, folder) = pulled();
    bind_as_copy(&folder, "Mine.md", ORIGINAL);
    state::unbind(&folder.core.conn().unwrap(), "Lost.md").unwrap();
    std::fs::remove_file(dir.path().join("Lost.md")).unwrap();
    kept_move(&folder, "Mine.md");
    (dir, folder)
}

#[test]
fn a_pull_withdraws_the_kept_moves_of_an_original_whose_file_is_its_copys() {
    let (dir, folder) = copied_and_kept();
    folder.pull().unwrap();
    assert_eq!(kept(&folder, ORIGINAL), Vec::<String>::new());
    assert_eq!(
        files(dir.path()),
        [at("Lost.md", ORIGINAL), at("Mine.md", OTHER)],
        "the person's file stays at its path and the original is written where the server places it"
    );
}

#[test]
fn a_planned_pull_withdraws_nothing() {
    let (dir, folder) = copied_and_kept();
    let before = kept(&folder, ORIGINAL);
    let mut plan = PullPlan::default();
    folder
        .pull_into(Some(&mut plan), &mut PullReport::default(), None)
        .unwrap();
    assert_eq!(kept(&folder, ORIGINAL), before);
    assert_eq!(files(dir.path()), [at("Mine.md", OTHER)]);
    // The witness: the same pull, not planned, withdraws the move.
    folder.pull().unwrap();
    assert_eq!(kept(&folder, ORIGINAL), Vec::<String>::new());
}

#[test]
fn an_original_with_a_file_of_its_own_keeps_its_kept_moves() {
    let (_dir, folder) = pulled();
    bind_as_copy(&folder, "Mine.md", ORIGINAL);
    kept_move(&folder, "Moved.md");
    let before = kept(&folder, ORIGINAL);
    folder.pull().unwrap();
    assert_eq!(kept(&folder, ORIGINAL), before);
    // The witness: once its file is gone, the same pull withdraws them.
    state::unbind(&folder.core.conn().unwrap(), "Moved.md").unwrap();
    folder.pull().unwrap();
    assert_eq!(kept(&folder, ORIGINAL), Vec::<String>::new());
}

#[test]
fn an_original_the_person_deleted_beside_an_old_copy_stays_deleted() {
    let (dir, folder) = pulled();
    bind_as_copy(&folder, "Mine.md", ORIGINAL);
    kept_move(&folder, "Moved.md");
    let deleted = folder.core.delete_item(ORIGINAL).unwrap();
    state::unbind(&folder.core.conn().unwrap(), "Lost.md").unwrap();
    std::fs::remove_file(dir.path().join("Lost.md")).unwrap();
    folder.pull().unwrap();
    assert_eq!(kept(&folder, ORIGINAL), Vec::<String>::new());
    let delete = store::queued_writes(&folder.core.conn().unwrap())
        .unwrap()
        .into_iter()
        .find(|row| row.id == deleted.id)
        .expect("the person's delete stays queued");
    assert_eq!(delete.kind, WriteKind::DeleteItem);
    assert_eq!(delete.verdict, None::<Verdict>);
    assert_eq!(files(dir.path()), [at("Mine.md", OTHER)]);
}

#[test]
fn a_folder_of_copies_with_no_kept_writes_reads_no_bindings() {
    let (_dir, folder) = pulled();
    {
        let mut conn = folder.core.conn().unwrap();
        let tx = conn.transaction().unwrap();
        let mine = state::bound_at(&tx, "Mine.md").unwrap().unwrap();
        for n in 0..1_000 {
            let mut copy = mine.clone();
            copy.path = format!("Copy {n}.md");
            copy.item_id = format!("01a00000-0000-7000-8000-{n:012}");
            copy.bases.copy_of = Some(ORIGINAL.into());
            state::bind(&tx, &copy).unwrap();
        }
        tx.commit().unwrap();
    }
    let read = || test_support::COPIES_READ.with(std::cell::Cell::get);
    let before = read();
    folder.withdraw_kept_moves_of_copied_files().unwrap();
    assert_eq!(read(), before);
    // The witness: one kept write makes the step read the copies.
    kept_move(&folder, "Moved.md");
    folder.withdraw_kept_moves_of_copied_files().unwrap();
    assert_eq!(read(), before + 1);
}

#[cfg(debug_assertions)]
#[test]
fn a_stop_between_reading_and_withdrawing_leaves_the_moves_for_the_next_pull() {
    let (dir, folder) = copied_and_kept();
    let before = kept(&folder, ORIGINAL);
    {
        let _stop = crate::fault::fail_on_this_thread("kept-moves-withdraw-stop");
        assert!(folder.pull().is_err());
    }
    assert_eq!(kept(&folder, ORIGINAL), before);
    assert_eq!(files(dir.path()), [at("Mine.md", OTHER)]);
    folder.pull().unwrap();
    assert_eq!(kept(&folder, ORIGINAL), Vec::<String>::new());
    assert_eq!(
        files(dir.path()),
        [at("Lost.md", ORIGINAL), at("Mine.md", OTHER)]
    );
}

/// A note whose copy a device made once, with no restore here.
const ELSEWHERE: &str = "01a00000-0000-7000-8000-0000000000ff";

fn moved_onto_mine(folder: &Folder) {
    folder
        .core
        .update_edge(
            ORIGINAL_EDGE,
            &EdgeEdit {
                properties: json!({ "path": "Mine.md" }).as_object().unwrap().clone(),
                base_version: Some(1),
                ..Default::default()
            },
        )
        .unwrap();
}

fn edge_moves(folder: &Folder) -> Vec<(String, String)> {
    let conn = folder.core.conn().unwrap();
    store::queued_writes(&conn)
        .unwrap()
        .into_iter()
        .filter(|row| row.kind == WriteKind::UpdateEdge)
        .map(|row| {
            (
                row.edge_id.clone().unwrap_or_default(),
                store::payload_of(&conn, &row.id).unwrap(),
            )
        })
        .collect()
}

#[test]
fn another_notes_unanswered_move_onto_an_ordinary_copys_path_takes_it() {
    let (dir, folder) = pulled();
    bind_as_copy(&folder, "Mine.md", ELSEWHERE);
    moved_onto_mine(&folder);
    folder.pull().unwrap();
    assert_eq!(
        files(dir.path()),
        [at("Mine (2).md", OTHER), at("Mine.md", ORIGINAL)]
    );
    assert_eq!(
        edge_moves(&folder),
        [
            (
                ORIGINAL_EDGE.to_string(),
                json!({ "properties": { "path": "Mine.md" }, "version": 1 }).to_string()
            ),
            (
                OTHER_EDGE.to_string(),
                json!({ "properties": { "path": "Mine (2).md" }, "version": 1 }).to_string()
            ),
        ],
        "the move is sent and the copy's placement follows its numbered file"
    );
}

#[test]
fn another_writers_move_onto_a_settled_copys_path_keeps_the_ordinary_order() {
    let (dir, folder) = pulled();
    bind_as_copy(&folder, "Mine.md", ELSEWHERE);
    {
        let conn = folder.core.conn().unwrap();
        let mut moved =
            store::testing::wire_edge(ORIGINAL_EDGE, ORIGINAL, &folder.folder, PLACEMENT_EDGE);
        moved.properties.insert("path".into(), json!("Mine.md"));
        moved.created_at = "2020-01-01T00:00:00Z".into();
        moved.version = 2;
        store::put_server_edge(&conn, &moved).unwrap();
    }
    folder.pull().unwrap();
    assert_eq!(
        files(dir.path()),
        [at("Mine (2).md", OTHER), at("Mine.md", ORIGINAL)]
    );
    assert_eq!(
        edge_moves(&folder),
        [(
            OTHER_EDGE.to_string(),
            json!({ "properties": { "path": "Mine (2).md" }, "version": 1 }).to_string()
        )],
    );
}
