use super::test_support::{id_at, renamed_on_the_server, watched_notes};
use super::*;

fn tagged_on_the_server(folder: &Folder, path: &str, tags: &[&str]) {
    let item = folder.core.get(&id_at(folder, path)).unwrap().unwrap();
    let mut wire = item.as_wire();
    wire.version += 1;
    let tags: Vec<String> = tags.iter().map(|tag| tag.to_string()).collect();
    crate::store::upsert_item(
        &folder.core.conn().unwrap(),
        &wire,
        Some(&tags),
        &Default::default(),
    )
    .unwrap();
}

#[test]
fn a_note_tagged_with_a_mark_name_follows_a_rename_made_elsewhere() {
    let (dir, folder, _server, _) = watched_notes(&["a.md", "b.md", "c.md"]);
    tagged_on_the_server(&folder, "a.md", &["placement_due", "copy_of"]);
    tagged_on_the_server(&folder, "b.md", &["kind"]);
    folder.pull().unwrap();
    let text = std::fs::read_to_string(dir.path().join("a.md")).unwrap();
    assert!(text.contains("placement_due"), "{text}");

    renamed_on_the_server(&folder, "a.md", "tagged", "tagged.md");
    renamed_on_the_server(&folder, "b.md", "plain", "plain.md");
    renamed_on_the_server(&folder, "c.md", "untouched", "untouched.md");
    folder.pull().unwrap();
    let mut files: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".md"))
        .collect();
    files.sort();
    assert_eq!(files, ["plain.md", "tagged.md", "untouched.md"]);
}
