use super::bases::{self, Mapped};
use super::test_support::{answered_notes_in, changed_elsewhere, read, settled_notes};
use super::*;

fn bound(folder: &Folder, path: &str) -> state::Bound {
    state::bound_at(&folder.core.conn().unwrap(), path)
        .unwrap()
        .unwrap()
}

fn unseeded(folder: &Folder) {
    let conn = folder.core.conn().unwrap();
    conn.execute("UPDATE folder_files SET bases = NULL", [])
        .unwrap();
    assert!(!state::records_unseeded(&conn).unwrap().is_empty());
}

fn fingerprint(folder: &Folder, item_id: &str) -> Option<String> {
    folder
        .core
        .get(item_id)
        .unwrap()
        .and_then(|item| item.fingerprint())
}

/// The base version and fingerprint of each update queued for the item.
fn updates(folder: &Folder, item_id: &str) -> Vec<(Option<i64>, Option<String>)> {
    let queue = folder.core.queue().unwrap();
    let conn = folder.core.conn().unwrap();
    queue
        .into_iter()
        .filter(|row| row.kind == WriteKind::UpdateItem && row.item_id.as_deref() == Some(item_id))
        .map(|row| {
            let print = conn
                .query_row(
                    "SELECT base_fingerprint FROM queue WHERE id = ?1",
                    [&row.id],
                    |found| found.get(0),
                )
                .unwrap();
            (row.base_version, print)
        })
        .collect()
}

fn edit(dir: &Path, name: &str, from: &str, to: &str) {
    let text = read(dir, name).unwrap();
    assert!(text.contains(from), "{text}");
    std::fs::write(dir.join(name), text.replace(from, to)).unwrap();
}

/// A note answered at version 1, then pulled at version 2, with nothing queued.
fn pulled_note() -> (super::test_support::ScannedDir, Folder, String) {
    let (dir, folder) = answered_notes_in(serde_json::json!({ "query": {} }), &["a.md"]);
    let item_id = bound(&folder, "a.md").item_id;
    changed_elsewhere(&folder, &item_id, "from b\n");
    folder.pull().unwrap();
    assert!(
        read(dir.path(), "a.md")
            .unwrap()
            .contains("marfa_version: 2")
    );
    assert!(folder.core.queue().unwrap().is_empty());
    (dir, folder, item_id)
}

#[test]
fn an_upgraded_note_that_shows_the_copy_is_seeded_at_its_line_and_its_save_names_the_fingerprint() {
    let (dir, folder, item_id) = pulled_note();
    unseeded(&folder);

    folder.scan().unwrap();
    let seeded = bound(&folder, "a.md").bases;
    assert!(seeded.seeded);
    let Mapped::Identified(generation) = seeded.for_line(2) else {
        panic!("{seeded:?}");
    };
    assert_eq!(generation.version, 2);
    assert_eq!(generation.fingerprint, fingerprint(&folder, &item_id));

    let at_2 = fingerprint(&folder, &item_id);
    edit(dir.path(), "a.md", "from b", "from a");
    folder.scan().unwrap();
    assert_eq!(updates(&folder, &item_id), [(Some(2), at_2)]);
}

#[test]
fn an_upgraded_note_behind_the_copy_is_seeded_empty_and_its_save_is_held() {
    let (dir, folder, item_id) = pulled_note();
    unseeded(&folder);
    changed_elsewhere(&folder, &item_id, "from c\n");

    folder.scan().unwrap();
    let seeded = bound(&folder, "a.md").bases;
    assert!(seeded.seeded);
    assert!(seeded.held.is_empty(), "{seeded:?}");

    edit(dir.path(), "a.md", "from b", "from a");
    let report = folder.scan().unwrap();
    assert_eq!(report.updated, 0, "{report:?}");
    assert!(updates(&folder, &item_id).is_empty());
    let held = bound(&folder, "a.md");
    assert!(held.unproven(), "{:?}", held.held);
    assert_eq!(held.held, Some(super::Hold::BaseUnproven));

    // The witness: the same save on a record that holds line 2 is sent.
    let (dir, folder, item_id) = pulled_note();
    edit(dir.path(), "a.md", "from b", "from a");
    folder.scan().unwrap();
    assert_eq!(updates(&folder, &item_id).len(), 1);
}

#[test]
fn an_unproven_file_that_comes_to_show_the_copy_is_bound_and_sends_nothing() {
    let (dir, folder, item_id) = pulled_note();
    unseeded(&folder);
    changed_elsewhere(&folder, &item_id, "from c\n");
    edit(dir.path(), "a.md", "from b", "from a");
    folder.scan().unwrap();
    assert!(bound(&folder, "a.md").unproven());

    edit(dir.path(), "a.md", "from a", "from c");
    edit(dir.path(), "a.md", "marfa_version: 2", "marfa_version: 3");
    folder.scan().unwrap();
    let adopted = bound(&folder, "a.md");
    assert!(!adopted.unproven(), "{:?}", adopted.held);
    assert!(updates(&folder, &item_id).is_empty());
    let Mapped::Identified(generation) = adopted.bases.for_line(3) else {
        panic!("{:?}", adopted.bases);
    };
    assert_eq!(generation.fingerprint, fingerprint(&folder, &item_id));
}

#[test]
fn an_upgraded_note_with_its_create_unanswered_is_seeded_waiting() {
    let (dir, folder) = settled_notes(&["a.md"]);
    let item_id = bound(&folder, "a.md").item_id;
    unseeded(&folder);

    folder.scan().unwrap();
    let seeded = bound(&folder, "a.md").bases;
    assert!(seeded.waiting(), "{seeded:?}");
    assert!(matches!(seeded.for_no_line(), Mapped::Waiting));

    std::fs::write(dir.path().join("a.md"), "---\ntitle: a.md\n---\nchanged\n").unwrap();
    folder.scan().unwrap();
    let queued = updates(&folder, &item_id);
    assert_eq!(queued.len(), 1, "{queued:?}");
    assert_eq!(queued[0].0, Some(0));
    assert!(!bound(&folder, "a.md").unproven());
}

#[test]
fn an_upgraded_note_whose_tag_waits_is_seeded_with_no_edit_waiting() {
    let (dir, folder, _) = pulled_note();
    edit(dir.path(), "a.md", "title:", "tags: [mine]\ntitle:");
    folder.scan().unwrap();
    assert_eq!(bound(&folder, "a.md").writes.queued.len(), 1);
    unseeded(&folder);
    folder.seed_unseeded().unwrap();
    assert_eq!(bound(&folder, "a.md").bases.sent_writes(), [""; 0]);
}

#[test]
fn an_upgraded_text_file_is_seeded_where_the_copy_renders_its_bytes() {
    let (_dir, folder) = answered_notes_in(serde_json::json!({ "query": {} }), &["a.txt"]);
    let item_id = bound(&folder, "a.txt").item_id;
    unseeded(&folder);

    folder.scan().unwrap();
    let seeded = bound(&folder, "a.txt").bases;
    let Mapped::Identified(generation) = seeded.for_no_line() else {
        panic!("{seeded:?}");
    };
    assert_eq!(generation.fingerprint, fingerprint(&folder, &item_id));

    // The witness: a copy that renders other bytes seeds nothing.
    unseeded(&folder);
    changed_elsewhere(&folder, &item_id, "elsewhere\n");
    folder.scan().unwrap();
    assert!(bound(&folder, "a.txt").bases.held.is_empty());
}

#[test]
fn a_held_unproven_file_that_is_renamed_or_removed_sends_no_move_or_delete() {
    let (dir, folder, item_id) = pulled_note();
    unseeded(&folder);
    changed_elsewhere(&folder, &item_id, "from c\n");
    edit(dir.path(), "a.md", "from b", "from a");
    folder.scan().unwrap();
    assert!(bound(&folder, "a.md").unproven());

    std::fs::rename(dir.path().join("a.md"), dir.path().join("b.md")).unwrap();
    folder.scan().unwrap();
    let followed = bound(&folder, "b.md");
    assert!(followed.unproven(), "{:?}", followed.held);
    assert!(
        state::bound_at(&folder.core.conn().unwrap(), "a.md")
            .unwrap()
            .is_none()
    );

    std::fs::remove_file(dir.path().join("b.md")).unwrap();
    folder.scan().unwrap();
    folder.scan().unwrap();
    assert!(bound(&folder, "b.md").unproven());
    let queue = folder.core.queue().unwrap();
    assert!(queue.is_empty(), "{queue:?}");
    assert_eq!(
        folder.core.get(&item_id).unwrap().unwrap().state,
        crate::model::ItemState::Active
    );
}

/// A note with an update sent from its file and not yet answered.
fn sending_note() -> (super::test_support::ScannedDir, Folder, String) {
    let (dir, folder, item_id) = pulled_note();
    edit(dir.path(), "a.md", "from b", "from a");
    folder.scan().unwrap();
    let sent = bound(&folder, "a.md").bases.sent_writes();
    assert_eq!(sent.len(), 1);
    (dir, folder, item_id)
}

#[test]
fn a_refused_send_leaves_the_record_and_a_dead_one_is_marked_dead() {
    for (verdict, dead) in [("refused", false), ("dead", true)] {
        let (_dir, folder, _) = sending_note();
        let write = bound(&folder, "a.md").bases.sent_writes().remove(0);
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                "UPDATE queue SET verdict = ?2 WHERE id = ?1",
                [&write, verdict],
            )
            .unwrap();

        folder.scan().unwrap();
        let settled = bound(&folder, "a.md").bases;
        assert!(settled.sent_writes().is_empty(), "{verdict}: {settled:?}");
        assert!(
            settled
                .held
                .iter()
                .all(|generation| generation.write() != Some(&write)),
            "{verdict}: {settled:?}"
        );
        assert_eq!(!settled.dead.is_empty(), dead, "{verdict}: {settled:?}");
    }
}

#[test]
fn a_save_the_device_refuses_leaves_all_it_changed_to_the_next_one() {
    type Step = fn(&Path);
    // Each save changes the text and what the type refuses, and the next mends only what was refused.
    let saves: [(&str, Step, Step); 2] = [
        (
            "a value refused beside an edit that is queued",
            |dir| {
                edit(dir, "a.md", "notes: one", "notes: two");
                edit(dir, "a.md", "count: 1", "count: many");
            },
            |dir| edit(dir, "a.md", "count: many", "count: 3"),
        ),
        (
            "a name refused as the title",
            |dir| std::fs::rename(dir.join("a.md"), dir.join("too long a name.md")).unwrap(),
            |dir| std::fs::rename(dir.join("too long a name.md"), dir.join("a.md")).unwrap(),
        ),
    ];
    for (name, refused, mended) in saves {
        let (dir, folder) = super::test_support::scanned_folder_with(
            serde_json::json!({ "query": {}, "defaults": { "type": "user.counted" } }),
            Some(serde_json::json!([{
                "id": "user.counted",
                "display_hints": { "title_field": "title", "body_field": "body" },
                "fields": {
                    "title": { "type": "string", "max_length": 9 },
                    "body": { "type": "string" },
                    "notes": { "type": "string" },
                    "count": { "type": "integer" },
                },
                "merge_policy": { "default": "keep_both_copies" },
            }])),
        );
        let text = "---\ntitle: a\nnotes: one\ncount: 1\n---\nread\n";
        std::fs::write(dir.path().join("a.md"), text).unwrap();
        assert_eq!(folder.scan().unwrap().created, 1);
        let item_id = super::test_support::landed(&folder, "a.md");
        {
            let conn = folder.core.conn().unwrap();
            conn.execute("DELETE FROM queue", []).unwrap();
            conn.execute(
                "UPDATE items SET version = 2, properties =
                   json_set(properties, '$.body', 'theirs', '$.count', 2) WHERE id = ?1",
                [&item_id],
            )
            .unwrap();
            let mut bound = state::bound_at(&conn, "a.md").unwrap().unwrap();
            let apart = |field: &str| {
                let shown = bases::Apart {
                    version: 1,
                    fingerprint: None,
                    held: None,
                    owed: false,
                    copy: None,
                };
                (field.to_string(), shown)
            };
            bound
                .bases
                .set_apart(["body", "count"].map(apart).into_iter().collect());
            state::bind(&conn, &bound).unwrap();
        }

        edit(dir.path(), "a.md", "read\n", "mine\n");
        refused(dir.path());
        let held = folder.scan().unwrap();
        assert_eq!(held.flagged[0].flag, "refused", "{name}: {held:?}");
        mended(dir.path());
        folder.scan().unwrap();

        let queue = folder.core.queue().unwrap();
        let sent: Vec<_> = queue
            .iter()
            .filter(|row| row.body["properties"]["body"] == "mine\n")
            .map(|row| row.base_version)
            .collect();
        assert_eq!(sent, [Some(1)], "{name}: {queue:?}");
    }
}

#[test]
fn a_withdrawn_send_leaves_the_record() {
    let (_dir, folder, _) = sending_note();
    let write = bound(&folder, "a.md").bases.sent_writes().remove(0);
    folder
        .core
        .conn()
        .unwrap()
        .execute("DELETE FROM queue WHERE id = ?1", [&write])
        .unwrap();

    folder.scan().unwrap();
    let settled = bound(&folder, "a.md").bases;
    assert!(settled.sent_writes().is_empty(), "{settled:?}");
    let Mapped::Identified(generation) = settled.for_line(2) else {
        panic!("{settled:?}");
    };
    assert_eq!(generation.version, 2);
}

#[cfg(debug_assertions)]
#[test]
fn seeding_stopped_part_way_is_finished_by_the_next_pass_and_seeds_the_same() {
    let (_dir, folder) = answered_notes_in(serde_json::json!({ "query": {} }), &["a.md", "b.md"]);
    for path in ["a.md", "b.md"] {
        changed_elsewhere(&folder, &bound(&folder, path).item_id, "from b\n");
    }
    folder.pull().unwrap();
    let clean = |folder: &Folder| {
        ["a.md", "b.md"].map(|path| {
            let mut bases = bound(folder, path).bases;
            bases.next = 0;
            serde_json::to_value(&bases.held).unwrap()
        })
    };
    let before = clean(&folder);
    unseeded(&folder);

    {
        let _stop = crate::fault::fail_on_this_thread("folder-seeded-one");
        assert!(folder.scan().is_err());
    }
    assert_eq!(
        state::records_unseeded(&folder.core.conn().unwrap())
            .unwrap()
            .len(),
        1
    );

    folder.scan().unwrap();
    assert!(
        state::records_unseeded(&folder.core.conn().unwrap())
            .unwrap()
            .is_empty()
    );
    let seeded = clean(&folder);
    for (before, seeded) in before.iter().zip(&seeded) {
        assert_eq!(
            before.as_array().unwrap().last().unwrap()["version"],
            seeded.as_array().unwrap().last().unwrap()["version"]
        );
    }
}

#[test]
fn an_upgraded_note_with_no_version_line_is_seeded_where_it_shows_the_copy() {
    let (dir, folder, item_id) = pulled_note();
    edit(dir.path(), "a.md", "marfa_version: 2\n", "");
    folder.scan().unwrap();
    assert!(folder.core.queue().unwrap().is_empty());
    unseeded(&folder);

    folder.scan().unwrap();
    let seeded = bound(&folder, "a.md").bases;
    let Mapped::Identified(generation) = seeded.for_no_line() else {
        panic!("{seeded:?}");
    };
    assert_eq!(generation.version, 2);
    assert_eq!(generation.fingerprint, fingerprint(&folder, &item_id));
}

#[test]
fn an_upgraded_note_an_older_release_marked_read_at_a_version_is_seeded_from_the_copy_alone() {
    let (_dir, folder, item_id) = pulled_note();
    let at_2 = fingerprint(&folder, &item_id);
    folder
        .core
        .conn()
        .unwrap()
        .execute("UPDATE folder_files SET content_hash = 'read@1'", [])
        .unwrap();
    unseeded(&folder);

    folder.seed_unseeded().unwrap();
    let seeded = bound(&folder, "a.md").bases;
    assert_eq!(seeded.for_line(1), Mapped::Unknown, "{seeded:?}");
    // The witness: the copy's own version is seeded.
    let Mapped::Identified(generation) = seeded.for_line(2) else {
        panic!("{seeded:?}");
    };
    assert_eq!((generation.version, &generation.fingerprint), (2, &at_2));
}

#[test]
fn an_upgraded_file_item_is_seeded_where_its_blob_is_the_copys() {
    for agreed in [true, false] {
        let (dir, folder) = super::test_support::scanned_folder();
        std::fs::write(dir.path().join("archive.bin"), [0x80_u8; 64]).unwrap();
        assert_eq!(folder.scan().unwrap().created, 1);
        super::test_support::landed(&folder, "archive.bin");
        let conn = folder.core.conn().unwrap();
        conn.execute("DELETE FROM queue", []).unwrap();
        if !agreed {
            conn.execute("UPDATE folder_files SET blob = 'another'", [])
                .unwrap();
        }
        drop(conn);
        unseeded(&folder);

        folder.seed_unseeded().unwrap();
        let seeded = bound(&folder, "archive.bin").bases;
        assert_eq!(
            matches!(seeded.for_no_line(), Mapped::Identified(_)),
            agreed,
            "{seeded:?}"
        );
    }
}
