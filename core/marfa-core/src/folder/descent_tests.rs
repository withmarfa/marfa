use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::json;

use super::descent::{broken_count, descent_broken, descents_broken_by_fill};
use super::test_support::{
    ScannedDir, bound_item, changed_elsewhere, trashed_elsewhere, watched_notes,
};
use super::*;
use crate::scripted::{Answer, Scripted, json as answered, refusal};

struct Broken {
    dir: ScannedDir,
    folder: Folder,
    server: Scripted,
    passes: watch::Passes,
    id: String,
    known: Value,
}

/// `Note.md`, known as version 1, whose item another client changed `times` times on the other side of a purge.
fn broken(times: usize) -> Broken {
    let (dir, folder, server, passes) = watched_notes(&["Note.md"]);
    let id = bound_item(&folder, "Note.md").unwrap();
    let known = snapshot(&folder.core.get(&id).unwrap().unwrap());
    for at in 0..times {
        changed_elsewhere(&folder, &id, &format!("theirs {at}\n"));
    }
    {
        let conn = folder.core.conn().unwrap();
        descent_broken(&conn, &id).unwrap();
        crate::reach::set_listed(&conn, &id, true).unwrap();
    }
    Broken {
        dir,
        folder,
        server,
        passes,
        id,
        known,
    }
}

fn snapshot(item: &Item) -> Value {
    json!({
        "version": item.version,
        "type": item.r#type,
        "tier": item.tier.map(|tier| tier.as_str()),
        "occurred_at": item.occurred_at,
        "source_id": item.source_id,
        "properties": item.properties,
    })
}

fn page(snapshots: &[&Value]) -> Answer {
    answered(
        200,
        &json!({"data": snapshots, "next_cursor": null}).to_string(),
    )
}

fn with_versions(item: &Item, snapshots: &[&Value], next: Option<&str>) -> Answer {
    let mut wire = snapshot(item);
    for (key, value) in [
        ("id", json!(item.id)),
        ("state", json!(item.state.as_str())),
        ("schema_version", json!(item.schema_version)),
        ("source", json!(item.source)),
        ("created_at", json!(item.created_at)),
        ("updated_at", json!(item.updated_at)),
        ("last_activity_at", json!(item.last_activity_at)),
    ] {
        wire[key] = value;
    }
    let read = json!({
        "item": wire,
        "metadata": {"tags": item.tags},
        "versions": {"data": snapshots, "next_cursor": next},
    });
    answered(200, &read.to_string())
}

/// Files known as version 2 of their items, whose copy holds version 1 again. Answers each item as it was at version 2.
fn behind(names: &[&str]) -> (ScannedDir, Folder, Scripted, Vec<Item>) {
    let (dir, folder, server, mut passes) = watched_notes(names);
    let ids: Vec<_> = (names.iter())
        .map(|name| bound_item(&folder, name).unwrap())
        .collect();
    for id in &ids {
        changed_elsewhere(&folder, id, "theirs\n");
    }
    passes.run(&folder, true).unwrap();
    let known = (ids.iter())
        .map(|id| folder.core.get(id).unwrap().unwrap())
        .collect();
    let back = "UPDATE items SET version = 1, properties = json_set(properties, '$.body', 'body\n')
                 WHERE type = 'core.note'";
    folder.core.conn().unwrap().execute(back, []).unwrap();
    (dir, folder, server, known)
}

#[test]
fn a_server_out_of_reach_is_asked_about_one_of_the_items_its_copy_is_behind_on() {
    let names = ["A.md", "B.md", "C.md"];
    let (dir, folder, server, items) = behind(&names);
    let asked = || -> usize {
        (items.iter())
            .map(|item| server.seen(&format!("/items/{}", item.id)).len())
            .sum()
    };
    for item in &items {
        let path = format!("/items/{}", item.id);
        server.on(&path, vec![refusal(503, "unavailable")]);
    }
    let left = folder.pull().unwrap();
    assert_eq!((left.unwritten, left.unasked, asked()), (3, true, 1));
    for item in &items {
        let path = format!("/items/{}", item.id);
        server.on(&path, vec![with_versions(item, &[], None)]);
    }
    for _ in 0..2 {
        let gone_on = folder.pull().unwrap();
        assert_eq!((gone_on.unwritten, gone_on.unasked, asked()), (0, false, 4));
    }
    for name in names {
        let text = std::fs::read_to_string(dir.path().join(name)).unwrap();
        assert!(text.contains("theirs"), "{name}: {text}");
    }
}

#[test]
fn a_file_whose_version_a_later_page_of_the_history_holds_takes_the_item_it_is_behind() {
    let (dir, folder, server, items) = behind(&["Note.md"]);
    let known = snapshot(&items[0]);
    let mut now = items[0].clone();
    now.version = 4;
    now.properties["body"] = "later\n".into();
    let path = format!("/items/{}", now.id);
    server.on(&path, vec![with_versions(&now, &[], Some("next"))]);
    server.on(&format!("{path}/versions"), vec![page(&[&known])]);
    assert_eq!(folder.pull().unwrap().rewritten, 1);
    let text = std::fs::read_to_string(dir.path().join("Note.md")).unwrap();
    assert!(text.contains("later"), "{text}");
}

impl Broken {
    fn history(&self, answer: Answer) {
        self.server
            .on(&format!("/items/{}/versions", self.id), vec![answer]);
    }

    fn asked(&self) -> usize {
        self.server
            .seen(&format!("/items/{}/versions", self.id))
            .len()
    }

    fn text(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("Note.md")).unwrap()
    }

    fn open(&self) -> usize {
        broken_count(&self.folder.core.conn().unwrap()).unwrap()
    }
}

#[test]
fn a_file_whose_version_the_history_holds_takes_the_later_one_after_one_question() {
    let note = broken(2);
    note.history(page(&[&note.known]));
    assert_eq!(note.folder.pull().unwrap().rewritten, 1);
    assert!(note.text().contains("theirs 1"));
    note.folder.pull().unwrap();
    assert_eq!((note.asked(), note.open()), (1, 0));
}

#[test]
fn a_file_whose_item_holds_its_content_is_not_asked_about() {
    for times in [0, 2] {
        let note = broken(times);
        if times > 0 {
            changed_elsewhere(&note.folder, &note.id, "body\n");
        }
        note.folder.pull().unwrap();
        assert_eq!((note.asked(), note.open()), (0, 0));
    }
}

#[test]
fn a_file_stays_to_be_asked_about_until_the_server_gives_its_item() {
    let note = broken(0);
    for (listed, open) in [(false, 1), (true, 0)] {
        let conn = note.folder.core.conn().unwrap();
        match listed {
            true => crate::reach::set_listed(&conn, &note.id, true).unwrap(),
            false => crate::reach::forget_listed(&conn, &note.id).unwrap(),
        }
        drop(conn);
        note.folder.pull().unwrap();
        assert_eq!((note.asked(), note.open()), (0, open));
    }
}

#[test]
fn a_history_with_other_content_at_the_files_version_stops_the_folder() {
    let mut note = broken(2);
    note.known["properties"]["body"] = "before the edit\n".into();
    note.history(page(&[&note.known]));
    let before = note.text();
    let refused = note.folder.pull().unwrap_err();
    assert!(refused.to_string().contains("server_restored"), "{refused}");
    assert_eq!(note.text(), before);
}

#[test]
fn a_history_that_does_not_hold_the_files_version_holds_the_file() {
    for silent in [page(&[]), refusal(403, "type_not_permitted")] {
        let note = broken(2);
        note.history(silent);
        let before = note.text();
        note.folder.pull().unwrap();
        assert_eq!(note.text(), before);
        let bound = state::bound_at(&note.folder.core.conn().unwrap(), "Note.md");
        assert!(bound.unwrap().unwrap().unproven());
        assert_eq!(note.open(), 0);
    }
}

#[test]
fn a_silent_history_is_a_thinned_one_only_where_the_server_holds_a_row_from_then_or_later_as_it_was()
 {
    for (written, given, changed, thinned) in [
        ("2026-01-03T00:00:00.000Z", true, false, true),
        ("2026-01-02T00:00:00.000Z", true, false, true),
        ("2026-01-01T23:59:59.999Z", true, false, false),
        ("2026-01-03T00:00:00.000Z", true, true, false),
        ("2026-01-03T00:00:00.000Z", false, false, false),
    ] {
        let (dir, folder, server, _) = watched_notes(&["Note.md", "Idle.md"]);
        let [id, idle] = ["Note.md", "Idle.md"].map(|name| bound_item(&folder, name).unwrap());
        {
            let conn = folder.core.conn().unwrap();
            let set = "UPDATE items SET updated_at = ?2 WHERE id = ?1";
            conn.execute(set, [&id, "2026-01-02T00:00:00.000Z"])
                .unwrap();
            conn.execute(set, [&idle, written]).unwrap();
            descents_broken_by_fill(&conn, None).unwrap();
            crate::reach::set_listed(&conn, &id, true).unwrap();
            if given {
                crate::reach::set_listed(&conn, &idle, true).unwrap();
            }
            if changed {
                conn.execute(set, [&idle, "2026-03-01T00:00:00.000Z"])
                    .unwrap();
            }
        }
        changed_elsewhere(&folder, &id, "theirs\n");
        let taken = || {
            let text = std::fs::read_to_string(dir.path().join("Note.md")).unwrap();
            text.contains("theirs")
        };
        let history = format!("/items/{id}/versions");
        server.on(&history, vec![refusal(503, "unavailable")]);
        assert_eq!(folder.pull().unwrap().unwritten, 1);
        assert!(!taken());
        server.on(&history, vec![page(&[])]);
        folder.pull().unwrap();
        assert_eq!(taken(), thinned, "{written} {given} {changed}");
        let open = broken_count(&folder.core.conn().unwrap()).unwrap();
        assert_eq!(open, usize::from(!given));
    }
}

#[test]
fn a_file_the_server_does_not_answer_for_stays_until_it_does() {
    let limit = || match refusal(429, "rate_limited") {
        Answer::Json { status, body, .. } => Answer::Json {
            status,
            body,
            headers: vec![("Retry-After".into(), "7".into())],
        },
        other => other,
    };
    for (unanswered, retry) in [
        (limit(), Some(Some(7))),
        (refusal(503, "unavailable"), None),
        (Answer::Dropped, None),
        (refusal(404, "item_not_found"), None),
    ] {
        let mut note = broken(2);
        note.history(unanswered);
        let before = note.text();
        let left = note.folder.pull().unwrap();
        assert_eq!((note.text(), left.unwritten, note.open()), (before, 1, 1));
        assert_eq!(
            left.limited.map(|limited| limited.retry_after_seconds),
            retry
        );
        assert!(left.flagged.iter().any(|file| file.path == "Note.md"));
        note.passes.run(&note.folder, false).unwrap();
        assert!(note.passes.failing(), "the watch does not ask again");
        note.history(page(&[&note.known]));
        note.passes.run(&note.folder, false).unwrap();
        assert!(note.text().contains("theirs 1"));
        assert!(!note.passes.failing());
    }
}

#[test]
fn a_purge_taken_while_the_server_answers_is_asked_about_again() {
    let note = broken(2);
    let ready = Arc::new(AtomicBool::new(false));
    note.history(Answer::WaitFor {
        ready: Arc::clone(&ready),
        answer: Box::new(page(&[&note.known])),
    });
    let before = note.text();
    std::thread::scope(|scope| {
        let pull = scope.spawn(|| note.folder.pull().unwrap());
        note.server.wait_for(
            &format!("/items/{}/versions", note.id),
            1,
            Duration::from_secs(10),
        );
        let conn = note.folder.core.conn().unwrap();
        crate::reach::purged(&conn).unwrap();
        descent_broken(&conn, &note.id).unwrap();
        drop(conn);
        ready.store(true, Ordering::Relaxed);
        assert_eq!(pull.join().unwrap().unwritten, 1);
    });
    assert_eq!((note.text(), note.open()), (before, 1));
    note.folder.pull().unwrap();
    assert!(note.text().contains("theirs 1"));
    assert_eq!((note.asked(), note.open()), (2, 0));
}

#[test]
fn a_file_of_an_item_in_the_bin_is_not_taken_away_unasked() {
    let note = broken(2);
    trashed_elsewhere(&note.folder, &note.id);
    let before = note.text();
    let bound = state::bound_at(&note.folder.core.conn().unwrap(), "Note.md")
        .unwrap()
        .unwrap();
    let mut context = crate::reach::Context::capture(&note.folder.core.conn().unwrap()).unwrap();
    assert!(matches!(
        note.folder.take_away(&bound, &mut context).unwrap(),
        pull::TakenAway::Held(_)
    ));
    let held = crate::store::items_by_ids(&note.folder.core.conn().unwrap(), &[note.id.clone()]);
    let item = held.unwrap().remove(0);
    note.server.on(
        &format!("/items/{}", note.id),
        vec![with_versions(&item, &[&note.known], None)],
    );
    assert_eq!(note.text(), before);
    assert_eq!((note.folder.pull().unwrap().removed, note.open()), (1, 0));
    assert!(!note.dir.path().join("Note.md").exists());
}

#[test]
fn a_fill_breaks_the_descent_of_what_the_log_purged_or_could_not_show() {
    let (_dir, folder, _server, _) =
        watched_notes(&["Kept.md", "Purged.md", "Withheld.md", "Ahead.md"]);
    let [kept, purged, withheld, ahead] = ["Kept.md", "Purged.md", "Withheld.md", "Ahead.md"]
        .map(|name| bound_item(&folder, name).unwrap());
    let mut tagged = folder.core.get(&ahead).unwrap().unwrap().as_wire();
    tagged.updated_at = "2026-01-03T00:00:00.000Z".into();
    let conn = folder.core.conn().unwrap();
    conn.execute(
        "UPDATE items SET updated_at = '2026-01-02T00:00:00.000Z'",
        [],
    )
    .unwrap();
    let catalog = crate::catalog::load(&conn).unwrap();
    crate::store::put_server_item(&conn, &tagged, None, &catalog).unwrap();
    let edited = [
        "INSERT INTO beneath (subject, id, row)
         SELECT 'item', id, json_object('updated_at', updated_at) FROM items WHERE id = ?1",
        "UPDATE items SET updated_at = '2026-01-04T00:00:00.000Z' WHERE id = ?1",
    ];
    for sql in edited {
        conn.execute(sql, [&kept]).unwrap();
    }
    conn.execute("DELETE FROM items WHERE id = ?1", [&withheld])
        .unwrap();
    let marked = || {
        let marks = crate::store::meta_under(&conn, "folder_descent_broken/").unwrap();
        crate::store::meta_delete_under(&conn, "folder_descent_broken/").unwrap();
        marks.into_iter().collect::<BTreeMap<_, _>>()
    };
    let ids = |marks: BTreeMap<String, String>| marks.into_keys().collect::<BTreeSet<_>>();
    descents_broken_by_fill(&conn, Some(&[purged.clone(), "elsewhere".into()])).unwrap();
    assert_eq!(
        ids(marked()),
        BTreeSet::from([purged.clone(), withheld.clone()])
    );

    let [stamped, unknown] = ["2026-01-02T00:00:00.000Z", "true"].map(String::from);
    descents_broken_by_fill(&conn, None).unwrap();
    // One made afresh after a cut one keeps its marks.
    let state = crate::store::META_HYDRATE_STATE;
    crate::store::meta_set(&conn, state, crate::store::HYDRATE_IN_PROGRESS).unwrap();
    descents_broken_by_fill(&conn, None).unwrap();
    let first = BTreeMap::from([
        (kept.clone(), stamped.clone()),
        (purged.clone(), stamped.clone()),
        (withheld.clone(), unknown.clone()),
        (ahead.clone(), unknown.clone()),
    ]);
    assert_eq!(marked(), first);

    crate::store::meta_delete(&conn, state).unwrap();
    descents_broken_by_fill(&conn, None).unwrap();
    crate::store::meta_delete(&conn, &format!("folder_descent_broken/{kept}")).unwrap();
    descents_broken_by_fill(&conn, None).unwrap();
    let mut second = first;
    second.insert(purged.clone(), unknown);
    assert_eq!(marked(), second);

    crate::store::purge_item(&conn, &purged).unwrap();
    crate::store::purge_item(&conn, "elsewhere").unwrap();
    assert_eq!(ids(marked()), BTreeSet::from([purged]));
}

#[test]
fn a_purged_item_whose_file_is_gone_is_not_kept_to_be_asked_about() {
    let note = broken(0);
    crate::store::purge_item(&note.folder.core.conn().unwrap(), &note.id).unwrap();
    assert_eq!((note.folder.pull().unwrap().removed, note.open()), (1, 1));
    note.folder.pull().unwrap();
    assert_eq!(note.open(), 0);
}
