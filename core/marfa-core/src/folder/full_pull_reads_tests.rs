use super::test_support::{ScannedDir, rendered_items, scanned_folder_with};
use super::*;
use crate::store::{self, ITEMS_LOADED, TITLES_READ, testing};
use serde_json::json;

const ROOT: &str = "01a00000-0000-7000-8000-0000000f0000";
const NOTES: usize = 20;
const LINKS: usize = 3;

fn id_of(note: usize) -> String {
    format!("01a00000-0000-7000-8000-0000000f{:04x}", note + 1)
}

fn put(folder: &Folder, id: &str, title: &str, body: &str, version: i64) {
    let conn = folder.core.conn().unwrap();
    let catalog = crate::catalog::load(&conn).unwrap();
    let mut item = testing::note(id, title, body, "2026-01-01T00:00:00Z");
    item.version = version;
    testing::put_event_item(&conn, &item, None, &catalog).unwrap();
}

fn body_of(note: usize) -> String {
    let links: Vec<String> = (1..=LINKS)
        .map(|step| format!("[[Note {}]]", (note + step) % NOTES))
        .collect();
    let embed = if note == 0 { " ![[missing.png]]" } else { "" };
    format!("See {}.{embed}\n", links.join(", "))
}

/// Notes beneath one root, each linked to the next ones, in step with their files.
fn notes_beneath_a_root() -> (ScannedDir, Folder) {
    let (dir, folder) = scanned_folder_with(json!({ "query": { "beneath": ROOT } }), None);
    {
        let conn = folder.core.conn().unwrap();
        for (key, value) in [
            (store::META_EVENT_CURSOR, "10"),
            (crate::reach::FENCE, crate::scripted::FENCE),
            (store::META_INSTANCE_ID, crate::scripted::INSTANCE),
            (store::META_SLICE_TYPES, "[\"core.note\"]"),
            (store::META_SLICE_TIER, "library"),
        ] {
            store::meta_set(&conn, key, value).unwrap();
        }
    }
    put(&folder, ROOT, "Root", "", 1);
    for note in 0..NOTES {
        put(&folder, &id_of(note), &format!("Note {note}"), "", 1);
    }
    let conn = folder.core.conn().unwrap();
    let edge = |id: String, from: &str, to: &str, kind: &str| {
        store::put_server_edge(&conn, &testing::wire_edge(&id, from, to, kind)).unwrap();
    };
    for note in 0..NOTES {
        edge(format!("beneath-{note}"), ROOT, &id_of(note), "parent-of");
        for step in 1..=LINKS {
            let target = id_of((note + step) % NOTES);
            edge(
                format!("link-{note}-{step}"),
                &id_of(note),
                &target,
                LINK_EDGE,
            );
        }
    }
    drop(conn);
    // The copy records what the links of a body name when the item next changes.
    for version in [2, 3] {
        for note in 0..NOTES {
            put(
                &folder,
                &id_of(note),
                &format!("Note {note}"),
                &body_of(note),
                version,
            );
        }
    }
    drop(folder);
    let folder = Folder::open(dir.path(), None).unwrap();
    (dir, folder)
}

#[test]
fn a_full_pull_loads_a_note_it_leaves_as_it_is_for_its_text_alone() {
    let (dir, folder) = notes_beneath_a_root();
    let mut selection = selective::Selection::default();
    let first = folder.pull_selecting(&mut selection).unwrap();
    assert_eq!(first.written, NOTES + 1, "{first:?}");
    folder.pull_selecting(&mut selection).unwrap();
    let resolved: i64 = folder
        .core
        .conn()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM body_names WHERE kind = 'link' AND state = 'resolved'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(resolved, (NOTES * LINKS) as i64);

    let changed = 7;
    let body = body_of(changed) + "\nChanged.\n";
    put(
        &folder,
        &id_of(changed),
        &format!("Note {changed}"),
        &body,
        4,
    );
    rendered_items();
    ITEMS_LOADED.take();
    TITLES_READ.take();
    let pulled = folder.pull_selecting(&mut selection).unwrap();
    let (loaded, titles) = (ITEMS_LOADED.take(), TITLES_READ.take());
    assert_eq!((pulled.written, pulled.rewritten), (0, 1), "{pulled:?}");
    let text = std::fs::read_to_string(dir.path().join("Note 7.md")).unwrap();
    assert!(text.ends_with("Changed.\n"), "{text}");
    let drawn = rendered_items();
    let left: Vec<(String, usize, usize)> = std::iter::once(("Root".to_string(), ROOT.to_string()))
        .chain((0..NOTES).map(|note| (format!("Note {note}"), id_of(note))))
        .filter(|(_, id)| !drawn.contains(id))
        .map(|(title, id)| (title, loaded[&id], titles[&id]))
        .collect();
    // The folder's members, the whole copy and the check that the server was not put back.
    assert!(left.len() > NOTES / 2, "{left:?}");
    assert!(
        left.iter()
            .all(|(_, loads, titles)| (*loads, *titles) == (3, 1)),
        "{left:?}"
    );
}
