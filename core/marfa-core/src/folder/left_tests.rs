use super::test_support::{folder_with, landed};
use super::*;

const ID: &str = "01a00000-0000-7000-8000-0000000000f1";

fn on_store(folder: &Folder, sql: &str) {
    folder.core.conn().unwrap().execute(sql, []).unwrap();
}

// A note whose second save the server refused, and a refused edge of the folder's own.
fn refused() -> (tempfile::TempDir, Folder, String) {
    let (dir, folder) = folder_with(ID, serde_json::json!({ "query": {} }), None);
    let path = dir.path().join("note.md");
    std::fs::write(&path, "words\n").unwrap();
    folder.scan().unwrap();
    let item = landed(&folder, "note.md");
    on_store(
        &folder,
        "UPDATE queue SET verdict = 'refused', reason = 'edge_exists' WHERE kind = 'create_edge'",
    );
    on_store(&folder, "DELETE FROM queue WHERE kind = 'create_item'");
    std::fs::write(&path, "only here\n").unwrap();
    assert_eq!(folder.scan().unwrap().updated, 1);
    on_store(
        &folder,
        "UPDATE queue SET verdict = 'refused', reason = 'item_not_found' WHERE kind = 'update_item'",
    );
    (dir, folder, item)
}

fn left(folder: &Folder) -> Vec<String> {
    let left = folder.left_changes().unwrap().into_iter();
    left.map(|left| left.item).collect()
}

#[test]
fn a_change_is_left_once_no_file_is_its_items() {
    let (dir, folder, item) = refused();
    assert!(left(&folder).is_empty());
    std::fs::remove_file(dir.path().join("note.md")).unwrap();
    assert!(folder.left_listed().unwrap().is_empty());
    assert_eq!(left(&folder), [item.as_str()]);
    on_store(&folder, "DELETE FROM folder_files");
    assert_eq!(folder.left_listed().unwrap().len(), 1);
    let edges = "SELECT count(*) FROM queue WHERE kind = 'create_edge' AND verdict = 'refused'";
    let conn = folder.core.conn().unwrap();
    let edges: i64 = conn.query_row(edges, [], |row| row.get(0)).unwrap();
    assert_eq!(edges, 1);
}

#[test]
fn a_change_of_a_carried_file_is_not_left() {
    let (dir, folder, item) = refused();
    std::fs::remove_file(dir.path().join("note.md")).unwrap();
    on_store(&folder, "DELETE FROM folder_files");
    on_store(
        &folder,
        &format!(
            "INSERT INTO folder_carried (item_id, home, carrier, since, content_hash, links, edge_lines)
             VALUES ('{item}', 'note.md', 'note.bin', '', '', '[]', '[]')"
        ),
    );
    assert!(left(&folder).is_empty());
    on_store(&folder, "DELETE FROM folder_carried");
    assert_eq!(left(&folder), [item.as_str()]);
}

#[test]
fn a_folder_is_not_removed_while_it_has_the_only_copy_of_a_change() {
    let (dir, folder, item) = refused();
    on_store(&folder, "DELETE FROM queue WHERE kind = 'create_edge'");
    std::fs::remove_file(dir.path().join("note.md")).unwrap();
    let refused = folder.remove().unwrap_err().to_string();
    assert!(refused.contains(&format!("--use-item={item}")), "{refused}");
    assert!(dir.path().join(STATE_DIR).exists());
}
