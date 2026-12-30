use super::test_support::{
    id_at, landed, read_items, rendered, rendered_items, settle, watched_notes, watched_notes_in,
};
use super::*;

fn files_of(dir: &Path) -> Vec<(String, String)> {
    let mut files: Vec<(String, String)> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_file())
        .map(|path| {
            (
                path.file_name().unwrap().to_string_lossy().into_owned(),
                std::fs::read_to_string(&path).unwrap(),
            )
        })
        .collect();
    files.sort();
    files
}

fn changed_on_the_server(folder: &Folder, path: &str, body: &str) {
    let conn = folder.core.conn().unwrap();
    let item_id = state::bound_at(&conn, path).unwrap().unwrap().item_id;
    let changed = conn
        .execute(
            "UPDATE items SET properties = json_set(properties, '$.body', ?2), version = version + 1 WHERE id = ?1",
            [item_id.as_str(), body],
        )
        .unwrap();
    assert_eq!(changed, 1);
}

#[test]
fn a_quiet_watch_pass_renders_no_file_and_one_after_a_change_to_the_copy_does() {
    let (dir, folder, _server, mut passes) = watched_notes(&["a.md", "b.md"]);
    for (full, body) in [(false, "quick"), (true, "full")] {
        let files = files_of(dir.path());
        passes.run(&folder, full).unwrap();
        assert_eq!(rendered(), 0, "a quiet pass, full: {full}");
        assert_eq!(files_of(dir.path()), files);

        // The witness: the same pass over a copy the server changed renders the files and writes the change.
        changed_on_the_server(&folder, "a.md", body);
        passes.run(&folder, full).unwrap();
        assert!(rendered() > 0, "full: {full}");
        let text = std::fs::read_to_string(dir.path().join("a.md")).unwrap();
        assert!(text.ends_with(body), "{text}");
        settle(&folder, &mut passes);
    }
}

fn settle_selecting(folder: &Folder, selection: &mut selective::Selection) {
    for _ in 0..8 {
        rendered_items();
        folder.pull_selecting(selection).unwrap();
        if rendered_items().is_empty() {
            return;
        }
    }
    panic!("selective pull did not settle");
}

fn assert_a_full_pull_changes_nothing(dir: &Path, folder: &Folder) {
    let before = files_of(dir);
    let full = folder.pull().unwrap();
    assert_eq!(full.written + full.rewritten + full.moved, 0, "{full:?}");
    assert_eq!(before, files_of(dir));
}

#[cfg(debug_assertions)]
#[test]
fn a_pull_after_a_one_file_change_reads_only_what_the_change_reaches() {
    let paths: Vec<String> = (0..40).map(|n| format!("n{n:02}.md")).collect();
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    let (dir, folder, _server, _) = watched_notes(&paths);
    referenced_on_the_server(&folder, "edge-0-1", "n00.md", "n01.md");
    changed_on_the_server(&folder, "n00.md", "[[n01.md]]");
    let linking = id_at(&folder, "n00.md");
    let mut selection = selective::Selection::default();
    settle_selecting(&folder, &mut selection);
    // The witness: a pull of every item reads the whole copy.
    read_items();
    folder.pull().unwrap();
    assert!(read_items() >= paths.len());
    let text = |path: &str| std::fs::read_to_string(dir.path().join(path)).unwrap_or_default();
    for case in [
        "edit",
        "server change",
        "rename",
        "delete",
        "relink after a retitle",
        "copy changed",
    ] {
        match case {
            "edit" => {
                std::fs::write(dir.path().join("n05.md"), text("n05.md") + "\nedited\n").unwrap();
                folder.scan().unwrap();
            }
            "server change" => changed_on_the_server(&folder, "n06.md", "from the server"),
            "rename" => {
                std::fs::rename(dir.path().join("n07.md"), dir.path().join("seventh.md")).unwrap();
                folder.scan().unwrap();
            }
            "delete" => {
                let id = id_at(&folder, "n08.md");
                folder
                    .core
                    .conn()
                    .unwrap()
                    .execute(
                        "UPDATE items SET state = 'trashed', version = version + 1 WHERE id = ?1",
                        [&id],
                    )
                    .unwrap();
            }
            "relink after a retitle" => {
                renamed_on_the_server(&folder, "n01.md", "bee", "bee.md");
            }
            "copy changed" => {
                let id = id_at(&folder, "n09.md");
                folder.core.conn().unwrap().execute(
                    "UPDATE items SET properties = json_set(properties, '$.title', 'bee'), version = version + 1 WHERE id = ?1",
                    [&id],
                ).unwrap();
                let failing = crate::fault::fail_on_this_thread("folder-pull-copy-changes");
                let error = folder.pull_selecting(&mut selection).unwrap_err();
                assert!(copy_changed(&error), "{error}");
                drop(failing);
            }
            _ => unreachable!(),
        }
        read_items();
        rendered_items();
        folder.pull_selecting(&mut selection).unwrap();
        let read = read_items();
        assert!(
            read > 0 && read < paths.len() / 4,
            "{case}: read {read} items"
        );
        let rendered = rendered_items();
        assert!(rendered.len() < paths.len() / 4, "{case}: {rendered:?}");
        match case {
            "edit" => assert!(text("n05.md").ends_with("\nedited\n"), "{}", text("n05.md")),
            "server change" => assert!(text("n06.md").ends_with("from the server")),
            "rename" => {
                assert!(!dir.path().join("n07.md").exists());
                assert!(!text("seventh.md").is_empty());
            }
            "delete" => assert!(!dir.path().join("n08.md").exists()),
            "relink after a retitle" => {
                assert!(text("n00.md").contains("[[bee]]"), "{}", text("n00.md"));
            }
            "copy changed" => assert!(rendered.contains(&linking), "{rendered:?}"),
            _ => unreachable!(),
        }
        settle_selecting(&folder, &mut selection);
        assert_a_full_pull_changes_nothing(dir.path(), &folder);
    }
}

fn held_ends(folder: &Folder) -> Vec<String> {
    let mut ends: Vec<String> = state::edge_ends(&folder.core.conn().unwrap())
        .unwrap()
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    ends.sort();
    ends
}

#[test]
fn a_narrow_pull_keeps_the_pins_of_the_ends_of_files_it_did_not_read() {
    const X: &str = "01a00000-0000-7000-8000-0000000000a1";
    const Y: &str = "01a00000-0000-7000-8000-0000000000a2";
    let (_dir, folder, _server, mut passes) = watched_notes_in(
        serde_json::json!({ "query": { "types": ["core.note"] } }),
        &["a.md", "b.md"],
    );
    {
        let conn = folder.core.conn().unwrap();
        for (id, edge, note) in [(X, "about-x", "a.md"), (Y, "about-y", "b.md")] {
            crate::store::put_server_item(
                &conn,
                &crate::store::testing::wire_item(
                    id,
                    "core.task",
                    "active",
                    "2026-01-01T00:00:00Z",
                    serde_json::json!({ "title": id }),
                ),
                None,
                &marfa_rules::catalog::Catalog::empty(),
            )
            .unwrap();
            let source = state::bound_at(&conn, note).unwrap().unwrap().item_id;
            crate::store::put_server_edge(
                &conn,
                &crate::store::testing::wire_edge(edge, &source, id, "about"),
            )
            .unwrap();
        }
    }
    settle(&folder, &mut passes);
    assert_eq!(
        held_ends(&folder),
        [X, Y],
        "the witness: both ends are held"
    );

    changed_on_the_server(&folder, "a.md", "from the server");
    passes.run(&folder, false).unwrap();
    assert_eq!(held_ends(&folder), [X, Y], "the pass that took the change");
    read_items();
    let mut late = 0;
    for tick in 0..9 {
        passes.tick(&folder).unwrap();
        assert_eq!(held_ends(&folder), [X, Y], "tick {tick}");
        let read = read_items();
        if tick >= 3 {
            late += read;
        }
    }
    assert_eq!(late, 0, "the watch is still reading items after it settled");
}

#[test]
fn a_title_another_item_takes_reaches_the_file_of_an_edge_not_its_own() {
    let (dir, folder, _server, _) = watched_notes(&["a.md", "b.md", "c.md"]);
    referenced_on_the_server(&folder, "edge-a-b", "a.md", "b.md");
    let a = id_at(&folder, "a.md");
    let c = id_at(&folder, "c.md");
    let mut selection = selective::Selection::default();
    settle_selecting(&folder, &mut selection);
    for title in ["b.md", "different"] {
        folder.core.conn().unwrap().execute(
            "UPDATE items SET properties = json_set(properties, '$.title', ?2), version = version + 1 WHERE id = ?1",
            [&c, title],
        ).unwrap();
        rendered_items();
        folder.pull_selecting(&mut selection).unwrap();
        assert!(
            rendered_items().contains(&a),
            "a not reached by collision {title}"
        );
        settle_selecting(&folder, &mut selection);
        assert_a_full_pull_changes_nothing(dir.path(), &folder);
    }
}

#[test]
fn a_title_another_item_takes_reaches_the_file_when_the_narrow_pull_falls_back() {
    let (dir, folder, _server, _) = watched_notes(&["a.md", "b.md", "c.md"]);
    referenced_on_the_server(&folder, "edge-a-b", "a.md", "b.md");
    let a = id_at(&folder, "a.md");
    let c = id_at(&folder, "c.md");
    let mut selection = selective::Selection::default();
    settle_selecting(&folder, &mut selection);
    for title in ["b.md", "different"] {
        folder.core.conn().unwrap().execute(
            "UPDATE items SET properties = json_set(properties, '$.title', ?2), version = version + 1 WHERE id = ?1",
            [&c, title],
        ).unwrap();
        selective::ATTACHED_LIMIT.with(|limit| limit.set(0));
        rendered_items();
        folder.pull_selecting(&mut selection).unwrap();
        selective::ATTACHED_LIMIT.with(|limit| limit.set(selective::MOST_ATTACHED));
        assert!(
            rendered_items().contains(&a),
            "a not reached by collision {title}"
        );
        settle_selecting(&folder, &mut selection);
        assert_a_full_pull_changes_nothing(dir.path(), &folder);
    }
}

#[cfg(debug_assertions)]
#[test]
fn a_narrow_pull_sends_a_refused_placement_once_the_key_is_granted_again() {
    let key = |grant: &str| {
        crate::scripted::json(
            200,
            &format!(r#"{{"id":"key","edge_permissions":{{"{grant}":"write"}}}}"#),
        )
    };
    let paths: Vec<String> = (0..12).map(|n| format!("n{n:02}.md")).collect();
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    let (_dir, folder, server, _) = watched_notes(&paths);
    server.on("/keys/current", vec![key("references")]);
    let id = id_at(&folder, "n00.md");
    let mut selection = selective::Selection::default();
    settle_selecting(&folder, &mut selection);

    folder.withhold(&id, "n00.md").unwrap();
    folder
        .core
        .conn()
        .unwrap()
        .execute(
            "DELETE FROM edges WHERE from_id = ?1 AND edge_type = ?2",
            [&id, PLACEMENT_EDGE],
        )
        .unwrap();
    settle_selecting(&folder, &mut selection);
    assert!(
        folder.placement(&id).unwrap().is_none(),
        "a placement was sent under the refusal that withholds it"
    );

    server.on("/keys/current", vec![key("*")]);
    *folder.key.lock().unwrap() = None;
    read_items();
    folder.pull_selecting(&mut selection).unwrap();
    assert!(
        read_items() < paths.len(),
        "the witness for a narrow pull: it read every item"
    );
    assert!(
        folder.placement(&id).unwrap().is_some(),
        "a narrow pull left a refused placement unsent after the key's grant was restored"
    );
}

#[test]
fn a_narrow_pull_shows_the_title_of_an_end_it_pinned() {
    const X: &str = "01a00000-0000-7000-8000-0000000000b1";
    let (dir, folder, server, _) = watched_notes_in(
        serde_json::json!({ "query": { "types": ["core.note"] } }),
        &["a.md"],
    );
    server.on(
        "/items/bulk-get",
        vec![crate::scripted::certified(crate::scripted::json(
            200,
            &serde_json::json!({
                "listed": [true],
                "data": [{
                    "id": X, "type": "core.task", "state": "active",
                    "properties": { "title": "xylophone" },
                    "version": 1, "schema_version": 1, "source": "test",
                    "occurred_at": "2026-01-01T00:00:00Z",
                    "created_at": "2026-01-01T00:00:00Z",
                    "updated_at": "2026-01-01T00:00:00Z", "last_activity_at": "2026-01-01T00:00:00Z"
                }],
                "metadata": [{ "item_id": X, "tags": [] }]
            })
            .to_string(),
        ))],
    );
    let mut selection = selective::Selection::default();
    settle_selecting(&folder, &mut selection);
    assert!(
        folder.core.get(X).unwrap().is_none(),
        "the witness: X is not held"
    );

    let a = id_at(&folder, "a.md");
    crate::store::put_server_edge(
        &folder.core.conn().unwrap(),
        &crate::store::testing::wire_edge("about-x", &a, X, "about"),
    )
    .unwrap();
    changed_on_the_server(&folder, "a.md", "from the server");
    folder.pull_selecting(&mut selection).unwrap();
    assert!(folder.core.get(X).unwrap().is_some(), "X was not pinned");
    let text = std::fs::read_to_string(dir.path().join("a.md")).unwrap();
    assert!(text.contains("xylophone"), "{text}");
    assert!(!text.contains(X), "{text}");
    settle_selecting(&folder, &mut selection);
    assert_a_full_pull_changes_nothing(dir.path(), &folder);
}

#[test]
fn a_name_a_pinned_end_takes_reaches_the_files_that_name_it_on_the_next_pull() {
    const X: &str = "01a00000-0000-7000-8000-0000000000b2";
    let (dir, folder, server, _) = watched_notes_in(
        serde_json::json!({ "query": { "types": ["core.note"] } }),
        &["a.md", "b.md", "c.md"],
    );
    server.on(
        "/items/bulk-get",
        vec![crate::scripted::certified(crate::scripted::json(
            200,
            &serde_json::json!({
                "listed": [true],
                "data": [{
                    "id": X, "type": "core.task", "state": "active",
                    "properties": { "title": "b.md" },
                    "version": 1, "schema_version": 1, "source": "test",
                    "occurred_at": "2026-01-01T00:00:00Z",
                    "created_at": "2026-01-01T00:00:00Z",
                    "updated_at": "2026-01-01T00:00:00Z", "last_activity_at": "2026-01-01T00:00:00Z"
                }],
                "metadata": [{ "item_id": X, "tags": [] }]
            })
            .to_string(),
        ))],
    );
    referenced_on_the_server(&folder, "edge-c-b", "c.md", "b.md");
    let mut selection = selective::Selection::default();
    settle_selecting(&folder, &mut selection);
    assert!(
        folder.core.get(X).unwrap().is_none(),
        "the witness: X is not held"
    );

    let a = id_at(&folder, "a.md");
    let c = id_at(&folder, "c.md");
    crate::store::put_server_edge(
        &folder.core.conn().unwrap(),
        &crate::store::testing::wire_edge("about-x", &a, X, "about"),
    )
    .unwrap();
    changed_on_the_server(&folder, "a.md", "from the server");
    rendered_items();
    folder.pull_selecting(&mut selection).unwrap();
    assert!(folder.core.get(X).unwrap().is_some(), "X was not pinned");
    assert!(
        !rendered_items().contains(&c),
        "the witness: the pull that pins X does not render c.md"
    );

    folder.pull_selecting(&mut selection).unwrap();
    assert!(
        rendered_items().contains(&c),
        "c.md was not rendered once b.md's name belonged to two items"
    );
    settle_selecting(&folder, &mut selection);
    assert_a_full_pull_changes_nothing(dir.path(), &folder);
}

#[test]
fn a_body_link_that_hides_an_edge_follows_the_retitle_of_its_target() {
    let (dir, folder, _server, _) = watched_notes(&["a.md", "b.md", "c.md"]);
    referenced_on_the_server(&folder, "edge-a-b", "a.md", "b.md");
    changed_on_the_server(&folder, "a.md", "[[b.md]]");
    let mut selection = selective::Selection::default();
    settle_selecting(&folder, &mut selection);
    assert!(
        !std::fs::read_to_string(dir.path().join("a.md"))
            .unwrap()
            .contains("references:")
    );
    renamed_on_the_server(&folder, "b.md", "bee", "bee.md");
    settle_selecting(&folder, &mut selection);
    let text = std::fs::read_to_string(dir.path().join("a.md")).unwrap();
    assert!(text.contains("[[bee]]"), "{text}");
    assert!(!text.contains("references:"), "{text}");
    assert_a_full_pull_changes_nothing(dir.path(), &folder);
}

#[test]
fn a_rename_on_disk_reaches_the_file_that_shows_the_path() {
    let (dir, folder, _server, _) = watched_notes(&["a.md", "b.md", "c.md"]);
    referenced_on_the_server(&folder, "edge-a-b", "a.md", "b.md");
    let a = id_at(&folder, "a.md");
    let mut selection = selective::Selection::default();
    settle_selecting(&folder, &mut selection);
    std::fs::rename(dir.path().join("b.md"), dir.path().join("renamed.md")).unwrap();
    folder.scan().unwrap();
    rendered_items();
    folder.pull_selecting(&mut selection).unwrap();
    assert!(rendered_items().contains(&a));
    settle_selecting(&folder, &mut selection);
    assert_a_full_pull_changes_nothing(dir.path(), &folder);
}

#[test]
fn a_change_to_the_types_the_generation_or_the_settings_renders_every_file() {
    let (dir, folder, _server, _) = watched_notes(&["a.md", "b.md", "c.md"]);
    let all: std::collections::BTreeSet<_> =
        ["a.md", "b.md", "c.md"].map(|p| id_at(&folder, p)).into();
    let mut selection = selective::Selection::default();
    settle_selecting(&folder, &mut selection);
    for kind in [
        "types",
        "edge_types",
        "declared_types",
        "generation",
        "settings",
    ] {
        {
            let conn = folder.core.conn().unwrap();
            match kind {
                "declared_types" => {
                    conn.execute(
                        "INSERT INTO declared_types (id, json) SELECT id, json FROM types LIMIT 1",
                        [],
                    )
                    .unwrap();
                }
                "types" | "edge_types" => {
                    let count = conn
                        .execute(&format!("UPDATE {kind} SET id = id"), [])
                        .unwrap();
                    assert!(count > 0, "empty {kind}");
                }
                "generation" => crate::reach::advance_generation(&conn).unwrap(),
                "settings" => {
                    conn.execute("UPDATE items SET properties = json_set(properties, '$.title', 'changed folder') WHERE id = ?1", [&folder.folder]).unwrap();
                }
                _ => unreachable!(),
            }
        }
        rendered_items();
        folder.pull_selecting(&mut selection).unwrap();
        assert_eq!(rendered_items(), all, "{kind}");
        settle_selecting(&folder, &mut selection);
        assert_a_full_pull_changes_nothing(dir.path(), &folder);
    }
}

#[test]
fn a_change_made_after_the_choice_is_rendered_by_the_next_pull() {
    let (dir, folder, _server, _) = watched_notes(&["a.md", "b.md"]);
    let mut selection = selective::Selection::default();
    settle_selecting(&folder, &mut selection);
    let settings = folder.settings().unwrap();
    let catalog = crate::catalog::load(&folder.core.conn().unwrap()).unwrap();
    let names = Names::load(&folder.core.conn().unwrap(), &catalog, &BoundFiles).unwrap();
    let mut pick = selection.begin(&folder).unwrap();
    selection
        .choose(&folder, &mut pick, &settings, &names)
        .unwrap();
    for p in ["a.md", "b.md"] {
        pick.settle(&id_at(&folder, p));
    }
    changed_on_the_server(&folder, "a.md", "arrived during pull");
    let members = folder.members(&settings).unwrap();
    selection.end(pick, &settings, names, members, HashSet::new());
    folder.pull_selecting(&mut selection).unwrap();
    assert!(
        std::fs::read_to_string(dir.path().join("a.md"))
            .unwrap()
            .ends_with("arrived during pull")
    );
    settle_selecting(&folder, &mut selection);
    assert_a_full_pull_changes_nothing(dir.path(), &folder);
}

#[test]
fn an_attachments_names_and_kind_reach_the_file_that_embeds_it() {
    let (dir, folder, _server, _) = watched_notes(&["a.md", "c.md"]);
    std::fs::write(dir.path().join("photo.bin"), "binary fixture").unwrap();
    folder.scan().unwrap();
    let file = landed(&folder, "photo.bin");
    let a = id_at(&folder, "a.md");
    folder
        .core
        .conn()
        .unwrap()
        .execute("DELETE FROM queue", [])
        .unwrap();
    let edge = crate::store::testing::wire_edge("attachment", &file, &a, ATTACHMENT_EDGE);
    crate::store::put_server_edge(&folder.core.conn().unwrap(), &edge).unwrap();
    changed_on_the_server(&folder, "a.md", "![[photo.bin]]");
    let mut selection = selective::Selection::default();
    settle_selecting(&folder, &mut selection);
    for change in ["title-and-path", "kind"] {
        match change {
            "title-and-path" => {
                renamed_on_the_server(&folder, "photo.bin", "image.bin", "image.bin")
            }
            _ => {
                folder
                    .core
                    .conn()
                    .unwrap()
                    .execute(
                        "UPDATE items SET type = 'core.note', version = version + 1 WHERE id = ?1",
                        [&file],
                    )
                    .unwrap();
            }
        }
        rendered_items();
        folder.pull_selecting(&mut selection).unwrap();
        assert!(
            rendered_items().contains(&a),
            "host not reached after {change}"
        );
        settle_selecting(&folder, &mut selection);
        assert_a_full_pull_changes_nothing(dir.path(), &folder);
    }
}

#[test]
fn a_change_to_what_the_filter_or_beneath_takes_in_renders_as_a_full_pull_does() {
    let (dir, folder, _server, _) = watched_notes(&["a.md", "b.md", "c.md", "d.md"]);
    let ids = ["a.md", "b.md", "c.md", "d.md"].map(|p| id_at(&folder, p));
    for (n, (from, to)) in [(0, 1), (1, 2), (2, 3)].into_iter().enumerate() {
        let edge = crate::store::testing::wire_edge(
            &format!("parent-{n}"),
            &ids[from],
            &ids[to],
            "parent-of",
        );
        crate::store::put_server_edge(&folder.core.conn().unwrap(), &edge).unwrap();
    }
    folder.core.conn().unwrap().execute("UPDATE items SET properties = json_set(properties, '$.query.beneath', ?2) WHERE id = ?1", [&folder.folder, &ids[0]]).unwrap();
    let mut selection = selective::Selection::default();
    settle_selecting(&folder, &mut selection);
    assert!(
        folder
            .members(&folder.settings().unwrap())
            .unwrap()
            .contains(&ids[3])
    );
    folder
        .core
        .conn()
        .unwrap()
        .execute("DELETE FROM edges WHERE id = 'parent-0'", [])
        .unwrap();
    assert!(
        !folder
            .members(&folder.settings().unwrap())
            .unwrap()
            .contains(&ids[3])
    );
    settle_selecting(&folder, &mut selection);
    assert_a_full_pull_changes_nothing(dir.path(), &folder);
    folder.core.conn().unwrap().execute("UPDATE items SET properties = json_set(json_remove(properties, '$.query.beneath'), '$.query.filter', 'properties.title eq \"c.md\"') WHERE id = ?1", [&folder.folder]).unwrap();
    settle_selecting(&folder, &mut selection);
    let c = &ids[2];
    folder.core.conn().unwrap().execute("UPDATE items SET properties = json_set(properties, '$.title', 'different'), version = version + 1 WHERE id = ?1", [c]).unwrap();
    assert!(
        !folder
            .members(&folder.settings().unwrap())
            .unwrap()
            .contains(c)
    );
    settle_selecting(&folder, &mut selection);
    assert_a_full_pull_changes_nothing(dir.path(), &folder);
}

#[test]
fn a_path_whose_file_has_an_item_holds_that_item_and_what_is_beneath_it() {
    let (_dir, folder, _server, _) = watched_notes(&["umbrella.md", "project.md", "child.md"]);
    let [umbrella, project, child] =
        ["umbrella.md", "project.md", "child.md"].map(|p| id_at(&folder, p));
    for (n, (from, to)) in [(&umbrella, &project), (&project, &child)]
        .into_iter()
        .enumerate()
    {
        let edge = crate::store::testing::wire_edge(&format!("parent-{n}"), from, to, "parent-of");
        crate::store::put_server_edge(&folder.core.conn().unwrap(), &edge).unwrap();
    }
    let members = |beneath: &str| {
        folder.core.conn().unwrap().execute("UPDATE items SET properties = json_set(properties, '$.query.beneath', ?2) WHERE id = ?1", [&folder.folder, beneath]).unwrap();
        let settings = folder.settings().unwrap();
        assert!(settings.pending_beneath().is_some());
        folder.members(&settings).unwrap()
    };
    assert_eq!(
        members("project.md"),
        HashSet::from([project.clone(), child.clone()])
    );
    assert!(members("missing.md").is_empty());
}

#[test]
fn an_edit_on_disk_then_withdrawn_renders_as_a_full_pull_does() {
    let (dir, folder, _server, _) = watched_notes(&["a.md", "b.md"]);
    let a = id_at(&folder, "a.md");
    let mut selection = selective::Selection::default();
    settle_selecting(&folder, &mut selection);
    let path = dir.path().join("a.md");
    let text = std::fs::read_to_string(&path)
        .unwrap()
        .replace("body", "edited body");
    std::fs::write(&path, text).unwrap();
    folder.scan().unwrap();
    settle_selecting(&folder, &mut selection);
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("edited body")
    );
    let queued = folder.core.queue().unwrap();
    assert!(!queued.is_empty());
    for write in queued {
        let conn = folder.core.conn().unwrap();
        let held = crate::store::held_for(&conn, &write.id).unwrap();
        crate::store::withdraw(&conn, &write, &held).unwrap();
    }
    settle_selecting(&folder, &mut selection);
    assert!(
        !folder.core.get(&a).unwrap().unwrap().properties["body"]
            .as_str()
            .unwrap()
            .contains("edited body")
    );
    assert_a_full_pull_changes_nothing(dir.path(), &folder);
}

#[test]
fn an_edge_outside_the_folder_with_unreadable_properties_does_not_stop_the_watch() {
    let (_dir, folder, _server, mut passes) = watched_notes(&["a.md", "b.md"]);
    let edge =
        crate::store::testing::wire_edge("outside-edge", "outside-a", "outside-b", LINK_EDGE);
    {
        let conn = folder.core.conn().unwrap();
        crate::store::put_server_edge(&conn, &edge).unwrap();
        conn.execute(
            "UPDATE edges SET properties = 'not-json' WHERE id = 'outside-edge'",
            [],
        )
        .unwrap();
    }
    folder.pull().unwrap();
    passes.run(&folder, false).unwrap();
}

fn referenced_on_the_server(folder: &Folder, id: &str, from: &str, to: &str) {
    let edge =
        crate::store::testing::wire_edge(id, &id_at(folder, from), &id_at(folder, to), LINK_EDGE);
    crate::store::put_server_edge(&folder.core.conn().unwrap(), &edge).unwrap();
}

fn renamed_on_the_server(folder: &Folder, path: &str, title: &str, to: &str) {
    let id = id_at(folder, path);
    let place = folder
        .core
        .edges_from(&id)
        .unwrap()
        .into_iter()
        .find(|edge| edge.edge_type == PLACEMENT_EDGE && edge.to_id == folder.folder)
        .unwrap();
    let mut edge = place.as_wire();
    edge.properties.insert("path".into(), serde_json::json!(to));
    edge.version += 1;
    let conn = folder.core.conn().unwrap();
    let changed = conn
        .execute(
            "UPDATE items SET properties = json_set(properties, '$.title', ?2), version = version + 1 WHERE id = ?1",
            [id.as_str(), title],
        )
        .unwrap();
    assert_eq!(changed, 1);
    crate::store::put_server_edge(&conn, &edge).unwrap();
}

fn titled_remotely(folder: &Folder, id: &str, title: &str, path: &str) {
    let conn = folder.core.conn().unwrap();
    crate::store::upsert_item(
        &conn,
        &crate::store::testing::note(id, title, "body", "2026-01-01T00:00:00Z"),
        None,
        &Default::default(),
    )
    .unwrap();
    let mut edge = crate::store::testing::wire_edge(
        &format!("{id}-place"),
        id,
        &folder.folder,
        PLACEMENT_EDGE,
    );
    edge.properties
        .insert("path".into(), serde_json::json!(path));
    crate::store::put_server_edge(&conn, &edge).unwrap();
}

fn quieted(folder: &Folder, passes: &mut watch::Passes) -> std::collections::BTreeSet<String> {
    rendered_items();
    let mut items = std::collections::BTreeSet::new();
    for _ in 0..5 {
        passes.run(folder, false).unwrap();
        let pass = rendered_items();
        if pass.is_empty() {
            return items;
        }
        items.extend(pass);
    }
    panic!("five passes over a folder after one change each rendered files");
}

fn first_missed(neighbors_left_out: bool) -> Option<&'static str> {
    let (dir, folder, _server, mut passes) = watched_notes(&["a.md", "b.md", "c.md", "d.md"]);
    selective::LEAVE_OUT_NEIGHBORS.with(|left_out| left_out.set(neighbors_left_out));
    let steps: [(&str, &dyn Fn()); 5] = [
        ("an edge from a to b", &|| {
            referenced_on_the_server(&folder, "edge-a-b", "a.md", "b.md");
        }),
        ("b renamed", &|| {
            renamed_on_the_server(&folder, "b.md", "bee", "b2.md")
        }),
        ("another item takes b's title", &|| {
            titled_remotely(
                &folder,
                "01a00000-0000-7000-8000-0000000000e1",
                "bee",
                "z.md",
            );
        }),
        ("an edge from c to d", &|| {
            referenced_on_the_server(&folder, "edge-c-d", "c.md", "d.md");
        }),
        ("c's body changed", &|| {
            changed_on_the_server(&folder, "c.md", "changed")
        }),
    ];
    let mut missed = None;
    for (step, change) in steps {
        change();
        quieted(&folder, &mut passes);
        let files = files_of(dir.path());
        let full = folder.pull().unwrap();
        if full.written + full.rewritten + full.moved > 0 || files_of(dir.path()) != files {
            missed = Some(step);
            break;
        }
        settle(&folder, &mut passes);
    }
    selective::LEAVE_OUT_NEIGHBORS.with(|left_out| left_out.set(false));
    missed
}

#[test]
fn a_watch_pull_renders_every_file_a_change_reaches_as_a_full_pull_would() {
    assert_eq!(first_missed(false), None);
}

#[test]
fn a_watch_pull_that_leaves_out_a_file_a_change_reaches_is_caught() {
    assert_eq!(first_missed(true), Some("b renamed"));
}

#[test]
fn a_watch_pull_renders_only_the_file_a_change_reaches_and_those_showing_its_item() {
    let (dir, folder, _server, mut passes) = watched_notes(&["a.md", "b.md", "c.md"]);
    let (a, b, c) = (
        id_at(&folder, "a.md"),
        id_at(&folder, "b.md"),
        id_at(&folder, "c.md"),
    );
    referenced_on_the_server(&folder, "edge-a-b", "a.md", "b.md");
    passes.run(&folder, false).unwrap();
    let text = std::fs::read_to_string(dir.path().join("a.md")).unwrap();
    assert!(text.contains("[[b.md]]"), "{text}");
    settle(&folder, &mut passes);

    // The witness: the first pull of a watch renders every file.
    let mut fresh = watch::Passes::default();
    fresh.run(&folder, false).unwrap();
    assert_eq!(
        rendered_items(),
        [&a, &b, &c].into_iter().cloned().collect()
    );
    settle(&folder, &mut fresh);

    renamed_on_the_server(&folder, "b.md", "bee", "b2.md");
    assert_eq!(
        quieted(&folder, &mut fresh),
        [&a, &b].into_iter().cloned().collect()
    );
    let text = std::fs::read_to_string(dir.path().join("a.md")).unwrap();
    assert!(text.contains("[[bee]]"), "{text}");
    assert!(dir.path().join("b2.md").exists());
}

#[cfg(debug_assertions)]
#[test]
fn the_hourly_full_render_tells_of_each_file_the_choice_left_out() {
    let (dir, folder, _server, mut passes) = watched_notes(&["a.md", "b.md"]);
    let narrow = crate::fault::fail_on_this_thread("folder-selection-narrow");
    changed_on_the_server(&folder, "a.md", "missed");
    passes.run(&folder, false).unwrap();
    drop(narrow);
    let text = std::fs::read_to_string(dir.path().join("a.md")).unwrap();
    assert!(!text.ends_with("missed"), "{text}");

    passes.run(&folder, true).unwrap();
    assert_eq!(rendered(), 0);
    assert_eq!(passes.missed, Vec::<String>::new());

    passes.render_all_next();
    passes.run(&folder, false).unwrap();
    assert_eq!(
        rendered_items(),
        [id_at(&folder, "a.md"), id_at(&folder, "b.md")].into()
    );
    let text = std::fs::read_to_string(dir.path().join("a.md")).unwrap();
    assert!(text.ends_with("missed"), "{text}");
    assert_eq!(passes.missed, ["a.md"]);
}

fn placed_path(folder: &Folder, id: &str) -> String {
    placement::placed_path(folder.placement(id).unwrap().as_ref()).unwrap()
}

#[cfg(debug_assertions)]
#[test]
fn a_file_renamed_with_the_text_that_embeds_it_while_a_pull_runs_keeps_its_new_name() {
    let (dir, folder, _server, _) = watched_notes(&["a.md"]);
    std::fs::write(dir.path().join("photo.bin"), "binary fixture").unwrap();
    folder.scan().unwrap();
    let file = landed(&folder, "photo.bin");
    let note = id_at(&folder, "a.md");
    folder
        .core
        .conn()
        .unwrap()
        .execute("DELETE FROM queue", [])
        .unwrap();
    let edge = crate::store::testing::wire_edge("attachment", &file, &note, ATTACHMENT_EDGE);
    crate::store::put_server_edge(&folder.core.conn().unwrap(), &edge).unwrap();
    changed_on_the_server(&folder, "a.md", "![](photo.bin)");
    let mut selection = selective::Selection::default();
    settle_selecting(&folder, &mut selection);
    changed_on_the_server(&folder, "a.md", "words ![](photo.bin)");
    let point = "folder-pull-embedded";
    crate::fault::arm(point);
    std::thread::scope(|scope| {
        let pulling = scope.spawn(|| folder.pull_selecting(&mut selection).unwrap());
        while crate::fault::waiting(point) == 0 {
            assert!(!pulling.is_finished(), "the pull did not stop at {point}");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        renamed_on_the_server(&folder, "photo.bin", "image.bin", "image.bin");
        changed_on_the_server(&folder, "a.md", "words ![](image.bin)");
        crate::fault::release(point);
    });
    assert_eq!(placed_path(&folder, &file), "image.bin");

    folder.pull_selecting(&mut selection).unwrap();
    assert_eq!(placed_path(&folder, &file), "image.bin");
    assert!(dir.path().join("image.bin").exists() && !dir.path().join("photo.bin").exists());
}

#[test]
fn a_text_written_into_one_file_leaves_a_rename_the_file_has_not_followed() {
    let (dir, folder, _server, _) = watched_notes(&["a.md"]);
    let id = id_at(&folder, "a.md");
    renamed_on_the_server(&folder, "a.md", "bee", "b.md");
    folder.write_alone(&id, false).unwrap();
    assert_eq!(placed_path(&folder, &id), "b.md");
    folder.pull().unwrap();
    assert!(dir.path().join("b.md").exists() && !dir.path().join("a.md").exists());
}

fn placed_remotely(folder: &Folder, path: &str) -> String {
    let id = "01a00000-0000-7000-8000-0000000000f9";
    let conn = folder.core.conn().unwrap();
    crate::store::upsert_item(
        &conn,
        &crate::store::testing::note(id, "remote", "body", "2026-01-01T00:00:00Z"),
        None,
        &Default::default(),
    )
    .unwrap();
    let mut edge =
        crate::store::testing::wire_edge("remote-place", id, &folder.folder, PLACEMENT_EDGE);
    edge.properties
        .insert("path".into(), serde_json::json!(path));
    crate::store::put_server_edge(&conn, &edge).unwrap();
    id.to_string()
}

fn nested_folder(dir: &Path) -> PathBuf {
    let state = dir.join(STATE_DIR);
    std::fs::create_dir_all(&state).unwrap();
    let store = state.join("core.sqlite");
    std::fs::write(&store, "").unwrap();
    store
}

fn quick_then_full(folder: &Folder, passes: &mut watch::Passes) {
    for full in [false, true, true] {
        passes.run(folder, full).unwrap();
    }
}

#[test]
fn a_watch_pass_writes_a_file_once_the_folder_around_its_path_is_gone() {
    let (dir, folder, _server, mut passes) = watched_notes(&["a.md"]);
    let boundary = nested_folder(&dir.path().join("nested"));
    placed_remotely(&folder, "nested/remote.md");
    quick_then_full(&folder, &mut passes);
    let file = dir.path().join("nested/remote.md");
    assert!(!file.exists());
    settle(&folder, &mut passes);
    passes.run(&folder, true).unwrap();
    assert_eq!(rendered(), 0, "a quiet full pass rendered a file");

    std::fs::remove_file(&boundary).unwrap();
    passes.run(&folder, false).unwrap();
    assert!(file.exists(), "the next pass left the file unwritten");
}

#[cfg(unix)]
#[test]
fn a_watch_pass_writes_a_file_once_a_link_in_its_path_is_gone() {
    let (dir, folder, _server, mut passes) = watched_notes(&["a.md"]);
    let away = tempfile::tempdir().unwrap();
    let link = dir.path().join("linked");
    std::os::unix::fs::symlink(away.path(), &link).unwrap();
    placed_remotely(&folder, "linked/remote.md");
    quick_then_full(&folder, &mut passes);
    let file = dir.path().join("linked/remote.md");
    assert!(!away.path().join("remote.md").exists());
    settle(&folder, &mut passes);

    std::fs::remove_file(&link).unwrap();
    passes.run(&folder, false).unwrap();
    assert!(file.exists(), "the next pass left the file unwritten");
    assert!(!away.path().join("remote.md").exists());
}

#[test]
fn a_watch_pass_takes_a_departed_file_away_once_the_folder_around_it_is_gone() {
    let (dir, folder, _server, mut passes) = watched_notes(&["a.md"]);
    let boundary = nested_folder(&dir.path().join("nested"));
    let file = dir.path().join("nested/old.md");
    let bytes = b"---\ntitle: old\n---\nold\n";
    std::fs::write(&file, bytes).unwrap();
    {
        let conn = folder.core.conn().unwrap();
        let id = "01a00000-0000-7000-8000-0000000000f8";
        crate::store::upsert_item(
            &conn,
            &crate::store::testing::wire_item(
                id,
                "core.note",
                "trashed",
                "2026-01-01T00:00:00Z",
                serde_json::json!({ "title": "old", "body": "old" }),
            ),
            None,
            &Default::default(),
        )
        .unwrap();
        state::bind(
            &conn,
            &state::Bound {
                path: "nested/old.md".into(),
                item_id: id.into(),
                identity: None,
                volume: state::Volume::Own,
                content_hash: state::hash(bytes),
                presentation: None,
                blob: None,
                written_hash: Some(state::hash(bytes)),
                links: Vec::new(),
                embeds: Vec::new(),
                lines: Vec::new(),
                edit_line: None,
                held: None,
                writes: state::Writes::default(),
                bases: Default::default(),
            },
        )
        .unwrap();
    }
    quick_then_full(&folder, &mut passes);
    assert!(file.exists());
    settle(&folder, &mut passes);

    std::fs::remove_file(&boundary).unwrap();
    passes.run(&folder, false).unwrap();
    assert!(!file.exists(), "the next pass left the file in place");
}

#[test]
fn a_quiet_watch_pass_puts_back_a_deleted_settings_file() {
    let (_dir, folder, _server, mut passes) = watched_notes(&["a.md"]);
    let path = folder.root.join(STATE_DIR).join(SETTINGS_FILE);
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    passes.run(&folder, false).unwrap();
    assert_eq!(rendered(), 0, "the pass pulled");
    assert_eq!(std::fs::read_to_string(&path).ok(), Some(text));
}

#[test]
fn a_settings_edit_to_a_folder_a_trash_holds_waits_until_the_trash_is_answered() {
    let (_dir, folder, server, _passes) = watched_notes(&["a.md"]);
    let path = folder.root.join(STATE_DIR).join(SETTINGS_FILE);
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, format!("{text}defaults:\n  tier: library\n")).unwrap();
    let door = format!("/folders/{}", folder.folder);
    let held = {
        let conn = folder.core.conn().unwrap();
        folder
            .core
            .hold_removing(
                &conn,
                vec![folder.folder.clone()],
                crate::store::Removing::Trash,
            )
            .unwrap()
    };
    let report = folder.send_settings_edit().unwrap();
    assert!(
        report.flagged.as_deref().is_some_and(
            |flag| flag.contains("not sent yet") && flag.contains("being moved to the bin")
        ),
        "{report:?}"
    );
    assert!(server.seen(&door).is_empty());

    // The witness: once the trash is answered, the same edit is sent.
    drop(held);
    folder.send_settings_edit().unwrap();
    assert_eq!(server.seen(&door).len(), 1);
}

#[test]
fn a_watch_pass_pulls_again_while_an_edge_end_is_unheld() {
    let (dir, folder, server, mut passes) = watched_notes(&["a.md"]);
    let gone = "01a00000-0000-7000-8000-0000000000e9";
    server.on(
        "/items/bulk-get",
        vec![crate::scripted::certified(crate::scripted::json(
            200,
            r#"{"data":[],"metadata":[],"listed":[]}"#,
        ))],
    );
    {
        let conn = folder.core.conn().unwrap();
        let item_id = state::bound_at(&conn, "a.md").unwrap().unwrap().item_id;
        crate::store::put_server_edge(
            &conn,
            &crate::store::testing::wire_edge("about-gone", &item_id, gone, "about"),
        )
        .unwrap();
    }
    passes.run(&folder, false).unwrap();
    assert!(rendered() > 0);
    assert!(
        std::fs::read_to_string(dir.path().join("a.md"))
            .unwrap()
            .contains(gone)
    );
    let end = "/items/bulk-get";
    for full in [false, true, false] {
        let asked = server.seen(end).len();
        passes.run(&folder, full).unwrap();
        assert_eq!(server.seen(end).len(), asked + 1, "full: {full}");
    }

    // The witness: once no line names the end, the passes settle and stop asking for it.
    folder
        .core
        .conn()
        .unwrap()
        .execute("DELETE FROM edges WHERE id = 'about-gone'", [])
        .unwrap();
    settle(&folder, &mut passes);
    let asked = server.seen(end).len();
    passes.run(&folder, true).unwrap();
    assert_eq!(rendered(), 0);
    assert_eq!(server.seen(end).len(), asked);
}
