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
    descent_broken(&folder.core.conn().unwrap(), &id).unwrap();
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
    // The server answers no history of an item in the bin, so the pull holds the file to be compared.
    assert_eq!(note.folder.pull().unwrap().removed, 0);
    assert_eq!((note.text(), note.asked(), note.open()), (before, 0, 0));
}

#[test]
fn a_fill_breaks_the_descent_of_what_the_log_purged_or_could_not_show() {
    let (_dir, folder, _server, _) = watched_notes(&["Kept.md", "Purged.md", "Withheld.md"]);
    let [kept, purged, withheld] =
        ["Kept.md", "Purged.md", "Withheld.md"].map(|name| bound_item(&folder, name).unwrap());
    let conn = folder.core.conn().unwrap();
    conn.execute("DELETE FROM items WHERE id = ?1", [&withheld])
        .unwrap();
    let marked = || {
        let marks = crate::store::meta_under(&conn, "folder_descent_broken/").unwrap();
        crate::store::meta_delete_under(&conn, "folder_descent_broken/").unwrap();
        marks.into_iter().map(|(id, _)| id).collect::<BTreeSet<_>>()
    };
    descents_broken_by_fill(&conn, Some(&[purged.clone(), "elsewhere".into()])).unwrap();
    assert_eq!(marked(), BTreeSet::from([purged.clone(), withheld.clone()]));
    descents_broken_by_fill(&conn, None).unwrap();
    assert_eq!(marked(), BTreeSet::from([kept, purged.clone(), withheld]));
    crate::store::purge_item(&conn, &purged).unwrap();
    crate::store::purge_item(&conn, "elsewhere").unwrap();
    assert_eq!(marked(), BTreeSet::from([purged]));
}
