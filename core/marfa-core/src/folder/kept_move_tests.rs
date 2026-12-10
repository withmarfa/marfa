//! Another writer's move onto the path of a file bound to a conflicted copy.

use serde_json::json;

use super::placement::PLACEMENT_EDGE;
use super::test_support::folder_with;
use super::*;
use crate::EdgeEdit;
use crate::model::WriteKind;
use crate::store::{self, meta_set};

const ORIGINAL: &str = "01a00000-0000-7000-8000-0000000000c1";
const ORIGINAL_EDGE: &str = "01a00000-0000-7000-8000-0000000000e1";
const OTHER: &str = "01a00000-0000-7000-8000-0000000000c2";
const OTHER_EDGE: &str = "01a00000-0000-7000-8000-0000000000e2";
/// A note whose copy a device made once.
const ELSEWHERE: &str = "01a00000-0000-7000-8000-0000000000ff";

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
