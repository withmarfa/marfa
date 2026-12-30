//! A paused removal goes on waiting for the files it holds, however few are left.

use super::test_support::{
    ScannedDir, answered_notes_in, deletes_queued, id_at, past_the_grace, set_item_state,
    trashed_elsewhere,
};
use super::*;

fn names(of: std::ops::Range<usize>) -> Vec<String> {
    of.map(|at| format!("n{at:02}.md")).collect()
}

struct Notes {
    dir: ScannedDir,
    away: tempfile::TempDir,
    folder: Folder,
}

impl Notes {
    fn new(query: Value) -> Notes {
        let all = names(0..40);
        let all: Vec<&str> = all.iter().map(String::as_str).collect();
        let (dir, folder) = answered_notes_in(serde_json::json!({ "query": query }), &all);
        folder.pull().unwrap();
        let away = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        Notes { dir, away, folder }
    }

    fn remove(&self, of: std::ops::Range<usize>) {
        for name in names(of) {
            std::fs::rename(self.dir.path().join(&name), self.away.path().join(name)).unwrap();
        }
    }

    fn put_back(&self, of: std::ops::Range<usize>) {
        for name in names(of) {
            std::fs::rename(self.away.path().join(&name), self.dir.path().join(name)).unwrap();
        }
    }

    // A scan that finds what is missing, then one past the grace of all of it.
    fn swept(&self) -> ScanReport {
        self.folder.scan().unwrap();
        let missing = state::journaled(&self.folder.core.conn().unwrap()).unwrap();
        for row in missing {
            past_the_grace(&self.folder, &row.path);
        }
        self.folder.scan().unwrap()
    }

    fn archive(&self, of: std::ops::Range<usize>) -> Vec<String> {
        let of = names(of);
        let items: Vec<String> = of.iter().map(|name| id_at(&self.folder, name)).collect();
        self.set_state(&items, "archived");
        items
    }

    fn set_state(&self, items: &[String], state: &str) {
        for item in items {
            set_item_state(&self.folder, item, state);
        }
    }

    fn ignore(&self, lists: &str) {
        let conn = self.folder.core.conn().unwrap();
        conn.execute(
            "UPDATE items SET properties = json_set(properties, '$.ignore', json(?1)) WHERE id = ?2",
            [lists, &self.folder.folder],
        )
        .unwrap();
    }

    // Whether a removal waits for an answer, and why the file at the path is held.
    fn asks(&self, path: &str) -> (bool, String) {
        let status = self.folder.status().unwrap();
        let file = status.files.into_iter().find(|file| file.path == path);
        (!status.to_confirm.is_empty(), file.unwrap().reason.unwrap())
    }

    fn status(&self) -> (usize, usize) {
        let paused = self.folder.status().unwrap().paused;
        (paused.disk, paused.pull)
    }
}

#[test]
fn a_paused_removal_sends_nothing_while_its_files_are_put_back_a_few_at_a_time() {
    let notes = Notes::new(serde_json::json!({}));
    let items: Vec<String> = names(0..20)
        .iter()
        .map(|name| id_at(&notes.folder, name))
        .collect();
    notes.remove(0..20);
    assert_eq!(notes.swept().paused, 20);

    for (back, left) in [(0..12, 8), (12..19, 1)] {
        notes.put_back(back);
        let report = notes.swept();
        assert_eq!((report.deleted, report.paused), (0, left), "{report:?}");
        assert_eq!(notes.status(), (left, 0));
    }
    notes.remove(30..33);
    let report = notes.swept();
    assert_eq!((report.deleted, report.paused), (0, 4), "{report:?}");
    assert!(deletes_queued(&notes.folder).is_empty());

    notes.put_back(19..20);
    notes.put_back(30..33);
    let report = notes.swept();
    assert_eq!((report.created, report.paused), (0, 0), "{report:?}");
    for (name, item) in names(0..20).iter().zip(&items) {
        assert_eq!(&id_at(&notes.folder, name), item);
    }
    // The witness: with nothing left waiting, as few files go.
    notes.remove(0..8);
    assert_eq!(notes.swept().deleted, 8);
}

#[test]
fn a_paused_removal_lets_go_of_a_file_whose_item_went_to_the_bin_elsewhere() {
    let notes = Notes::new(serde_json::json!({}));
    let binned: Vec<String> = names(0..19)
        .iter()
        .map(|name| id_at(&notes.folder, name))
        .collect();
    notes.remove(0..20);
    assert_eq!(notes.swept().paused, 20);
    for item in &binned {
        trashed_elsewhere(&notes.folder, item);
    }
    let report = notes.swept();
    assert_eq!((report.deleted, report.paused), (0, 1), "{report:?}");
    let bound = state::bound_paths(&notes.folder.core.conn().unwrap()).unwrap();
    assert_eq!(bound.len(), 21, "{bound:?}");
    assert!(deletes_queued(&notes.folder).is_empty());
}

#[test]
fn a_missing_file_whose_item_is_in_the_bin_counts_toward_no_removal() {
    let notes = Notes::new(serde_json::json!({}));
    let binned: Vec<String> = names(0..11)
        .iter()
        .map(|name| id_at(&notes.folder, name))
        .collect();
    for item in &binned {
        trashed_elsewhere(&notes.folder, item);
    }
    notes.remove(0..12);
    let report = notes.swept();
    assert_eq!((report.deleted, report.paused), (1, 0), "{report:?}");
}

#[test]
fn a_paused_pull_removal_takes_no_file_away_while_its_items_come_back_a_few_at_a_time() {
    let notes = Notes::new(serde_json::json!({ "state": ["active"] }));
    let folder = &notes.folder;
    let items: Vec<String> = names(0..40)
        .iter()
        .map(|name| id_at(folder, name))
        .collect();
    let files = || {
        let names = names(0..40);
        let there = names
            .iter()
            .filter(|name| notes.dir.path().join(name).exists());
        there.count()
    };
    for item in &items[..20] {
        set_item_state(folder, item, "archived");
    }
    assert_eq!(folder.pull().unwrap().paused, 20);

    for item in &items[..15] {
        set_item_state(folder, item, "active");
    }
    let pulled = folder.pull().unwrap();
    assert_eq!((pulled.removed, pulled.paused), (0, 5), "{pulled:?}");
    set_item_state(folder, &items[30], "archived");
    std::fs::rename(
        notes.dir.path().join("n19.md"),
        notes.dir.path().join("moved.md"),
    )
    .unwrap();
    folder.scan().unwrap();
    let pulled = folder.pull().unwrap();
    assert_eq!((pulled.removed, pulled.paused), (0, 6), "{pulled:?}");
    assert_eq!(notes.status(), (0, 6));
    assert_eq!(files(), 39);

    for item in items[15..20].iter().chain(&items[30..31]) {
        set_item_state(folder, item, "active");
    }
    assert_eq!(folder.pull().unwrap().paused, 0);
    // The witness: with nothing left waiting, as few files go.
    for item in &items[..5] {
        set_item_state(folder, item, "archived");
    }
    assert_eq!(folder.pull().unwrap().removed, 5);
}

#[test]
fn what_a_confirm_could_not_decide_is_judged_anew_and_no_later_deletion_waits_for_it() {
    let notes = Notes::new(serde_json::json!({}));
    notes.remove(0..20);
    assert_eq!(notes.swept().paused, 20);
    notes.remove(20..23);
    assert_eq!(notes.folder.scan().unwrap().paused, 23);
    let (asks, why) = notes.asks("n20.md");
    assert!(asks && why.contains("waits for your answer"), "{why}");
    let confirmed = notes.folder.confirm(ConfirmKind::Every, None).unwrap();
    assert_eq!((confirmed.deleted, confirmed.unsure.len()), (20, 3));
    assert_eq!(notes.status(), (3, 0));
    let (asks, why) = notes.asks("n20.md");
    assert!(
        !asks && why.contains("the next push or scan judges it"),
        "{why}"
    );

    notes.remove(30..31);
    let report = notes.swept();
    assert_eq!((report.deleted, report.paused), (4, 0), "{report:?}");
    assert_eq!(notes.status(), (0, 0));
}

#[test]
fn what_a_confirm_could_not_decide_waits_again_where_it_is_a_large_removal() {
    let notes = Notes::new(serde_json::json!({}));
    notes.remove(0..20);
    assert_eq!(notes.folder.scan().unwrap().paused, 20);
    assert_eq!(
        notes
            .folder
            .confirm(ConfirmKind::Every, None)
            .unwrap()
            .unsure
            .len(),
        20
    );
    assert_eq!(notes.swept().paused, 20);
    notes.put_back(0..15);
    let report = notes.swept();
    assert_eq!((report.deleted, report.paused), (0, 5), "{report:?}");
}

#[cfg(debug_assertions)]
#[test]
fn files_a_confirm_could_not_take_away_are_judged_anew() {
    let notes = Notes::new(serde_json::json!({ "state": ["active"] }));
    let items = notes.archive(0..20);
    assert_eq!(notes.folder.pull().unwrap().paused, 20);
    let confirmed = {
        let _unsupported = crate::fault::fail_on_this_thread("rename-new-unsupported");
        notes.folder.confirm(ConfirmKind::Every, None).unwrap()
    };
    assert_eq!((confirmed.removed, confirmed.refused.len()), (0, 20));
    assert_eq!(notes.status(), (0, 20));
    let (asks, why) = notes.asks("n00.md");
    assert!(!asks && why.contains("the next pull judges it"), "{why}");
    notes.set_state(&items[..15], "active");
    let pulled = notes.folder.pull().unwrap();
    assert_eq!((pulled.removed, pulled.paused), (5, 0), "{pulled:?}");
}

#[test]
fn an_edited_file_leaves_a_paused_pull_removal_once_its_edit_is_sent() {
    let notes = Notes::new(serde_json::json!({ "state": ["active"] }));
    let folder = &notes.folder;
    let items = notes.archive(0..20);
    assert_eq!(folder.pull().unwrap().paused, 20);
    let edited = notes.dir.path().join("n00.md");
    let text = std::fs::read_to_string(&edited).unwrap();
    std::fs::write(&edited, format!("{text}more words\n")).unwrap();
    assert_eq!(folder.scan().unwrap().updated, 1);
    notes.set_state(&items[1..], "active");
    let pulled = folder.pull().unwrap();
    assert_eq!((pulled.kept, pulled.paused), (1, 1), "{pulled:?}");

    let conn = folder.core.conn().unwrap();
    conn.execute("DELETE FROM queue", []).unwrap();
    drop(conn);
    let pulled = folder.pull().unwrap();
    assert_eq!((pulled.kept, pulled.paused), (1, 0), "{pulled:?}");
    assert!(edited.exists());
    notes.archive(30..31);
    assert_eq!(folder.pull().unwrap().removed, 1);
}

#[test]
fn a_file_the_lists_leave_out_leaves_a_paused_removal() {
    let notes = Notes::new(serde_json::json!({}));
    notes.remove(0..20);
    assert_eq!(notes.swept().paused, 20);
    notes.put_back(0..15);
    notes.ignore("[\"n1*\"]");
    let report = notes.swept();
    assert_eq!((report.deleted, report.paused), (0, 0), "{report:?}");
    assert_eq!(notes.status(), (0, 0));

    let notes = Notes::new(serde_json::json!({ "state": ["active"] }));
    let items = notes.archive(0..20);
    assert_eq!(notes.folder.pull().unwrap().paused, 20);
    notes.set_state(&items[..15], "active");
    notes.ignore("[\"n1*\"]");
    let pulled = notes.folder.pull().unwrap();
    assert_eq!((pulled.removed, pulled.paused), (0, 0), "{pulled:?}");
    assert_eq!(notes.status(), (0, 0));
}

#[test]
fn a_confirm_of_what_was_shown_takes_nothing_that_came_back_or_went_since() {
    let notes = Notes::new(serde_json::json!({}));
    notes.remove(0..12);
    assert_eq!(notes.swept().paused, 12);
    let shown = notes.folder.status().unwrap().to_confirm;
    assert_eq!((shown.len(), shown[0].count), (1, 12));
    notes.put_back(0..1);
    notes.remove(12..20);
    let confirmed = notes
        .folder
        .confirm(ConfirmKind::Removals, Some(&shown[0].digest))
        .unwrap();
    assert_eq!(confirmed.deleted, 11, "{confirmed:?}");
    assert_eq!(deletes_queued(&notes.folder).len(), 11);
}
