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
