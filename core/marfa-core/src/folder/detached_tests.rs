use super::test_support::{
    FILES_CAPTURED, OnAnotherVolume, ScannedDir, bound_paths, deletes_queued, id_at, kept, landed,
    past_the_grace, scanned_folder, watched_notes,
};
use super::*;

const AWAY: [&str; 3] = ["Archive/a.txt", "Archive/b.txt", "Archive/deep/c.txt"];

struct Synced {
    dir: ScannedDir,
    folder: Folder,
    outside: tempfile::TempDir,
    volume: Option<OnAnotherVolume>,
}

impl Synced {
    fn new(on_a_volume: bool) -> Synced {
        let (dir, folder) = scanned_folder();
        let archive = dir.path().join("Archive");
        std::fs::create_dir_all(archive.join("deep")).unwrap();
        let volume = on_a_volume.then(|| OnAnotherVolume::at(&archive));
        let here: Vec<String> = (0..20).map(|at| format!("n{at:02}.txt")).collect();
        for name in here.iter().map(String::as_str).chain(AWAY) {
            std::fs::write(dir.path().join(name), format!("{name}\n")).unwrap();
        }
        folder.scan().unwrap();
        for name in here.iter().map(String::as_str).chain(AWAY) {
            landed(&folder, name);
        }
        let conn = folder.core.conn().unwrap();
        conn.execute("DELETE FROM queue", []).unwrap();
        drop(conn);
        Synced {
            outside: tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap(),
            dir,
            folder,
            volume,
        }
    }

    fn archive(&self) -> PathBuf {
        self.dir.path().join("Archive")
    }

    fn take_away(&mut self) {
        self.volume = None;
        std::fs::rename(self.archive(), self.outside.path().join("Archive")).unwrap();
    }

    fn put_back(&mut self, on_a_volume: bool) {
        std::fs::rename(self.outside.path().join("Archive"), self.archive()).unwrap();
        self.volume = on_a_volume.then(|| OnAnotherVolume::at(&self.archive()));
    }

    fn link(&self) {
        std::os::unix::fs::symlink(self.outside.path().join("Archive"), self.archive()).unwrap();
    }

    fn swept(&self) -> ScanReport {
        self.folder.scan().unwrap();
        let conn = self.folder.core.conn().unwrap();
        let long_ago = "UPDATE folder_journal SET missing_since = '2026-01-01T00:00:00.000Z'";
        conn.execute(long_ago, []).unwrap();
        drop(conn);
        self.folder.scan().unwrap()
    }

    fn held(&self) -> Vec<String> {
        let held = self.folder.held_files().unwrap();
        held.into_iter().map(|file| file.path).collect()
    }
}

#[test]
fn the_files_of_a_directory_that_became_a_link_are_held_until_it_is_back() {
    let mut synced = Synced::new(false);
    let before = bound_paths(&synced.folder);
    synced.take_away();
    synced.link();
    let unscanned = synced.folder.status().unwrap();
    assert!(unscanned.directories.iter().any(|dir| dir.flag == "link"));

    let report = synced.swept();
    assert_eq!((report.deleted, report.unreached), (0, 3), "{report:?}");
    assert_eq!(report.directories[0].path, "Archive");
    assert_eq!(synced.held(), AWAY);
    let status = synced.folder.status().unwrap();
    let file = status.files.iter().find(|file| file.path == AWAY[0]);
    let file = file.unwrap();
    assert_eq!((file.status, file.flag), ("held", Some("unsure")));
    assert!(file.reason.as_ref().unwrap().contains("Archive"));

    // The link goes some time before the directory is back.
    std::fs::remove_file(synced.archive()).unwrap();
    assert_eq!(synced.swept().deleted, 0);
    synced.put_back(false);
    let report = synced.swept();
    assert_eq!((report.created, report.unsure.len()), (0, 0), "{report:?}");
    assert!(synced.held().is_empty());
    assert_eq!(bound_paths(&synced.folder), before);

    // The witness: the directory removed.
    std::fs::remove_dir_all(synced.archive()).unwrap();
    assert_eq!(synced.swept().trashed, AWAY);
}

#[test]
fn the_files_of_a_volume_that_is_away_are_held_until_it_is_back() {
    for mount_point_stays in [true, false] {
        let mut synced = Synced::new(true);
        let before = bound_paths(&synced.folder);
        synced.take_away();
        if mount_point_stays {
            std::fs::create_dir(synced.archive()).unwrap();
        }
        let report = synced.swept();
        assert_eq!((report.deleted, report.unreached), (0, 3), "{report:?}");
        assert_eq!(report.directories[0].flag, "volume");
        assert_eq!(synced.held(), AWAY);

        if mount_point_stays {
            std::fs::remove_dir(synced.archive()).unwrap();
        }
        synced.put_back(true);
        let report = synced.swept();
        assert_eq!((report.created, report.directories.len()), (0, 0));
        assert!(synced.held().is_empty());
        assert_eq!(bound_paths(&synced.folder), before);

        // The witness: a file deleted on the volume while it is connected.
        std::fs::remove_file(synced.dir.path().join(AWAY[0])).unwrap();
        assert_eq!(synced.swept().trashed, [AWAY[0]]);
    }
}

#[test]
fn files_whose_directory_another_volume_took_the_place_of_are_held() {
    for on_a_volume in [true, false] {
        let mut synced = Synced::new(on_a_volume);
        synced.take_away();
        std::fs::create_dir(synced.archive()).unwrap();
        synced.volume = Some(OnAnotherVolume::at(&synced.archive()));
        assert_eq!(synced.swept().deleted, 0);
        assert_eq!(synced.held(), AWAY);
    }
}

#[test]
fn a_file_deleted_in_a_folder_whose_own_volume_was_mounted_again_goes_to_the_bin() {
    let synced = Synced::new(false);
    synced.folder.scan().unwrap();
    // As a restart leaves them: each identity names the number the volume had.
    let conn = synced.folder.core.conn().unwrap();
    let renumbered =
        "UPDATE folder_files SET identity = '7' || substr(identity, instr(identity, ':'))";
    conn.execute(renumbered, []).unwrap();
    drop(conn);
    std::fs::remove_file(synced.dir.path().join("n00.txt")).unwrap();
    std::fs::remove_file(synced.dir.path().join(AWAY[0])).unwrap();
    assert_eq!(synced.swept().trashed, [AWAY[0], "n00.txt"]);
}

#[test]
fn files_moved_out_of_a_directory_that_became_a_link_are_followed() {
    let mut synced = Synced::new(false);
    let item = id_at(&synced.folder, AWAY[0]);
    let moved = synced.dir.path().join("moved.txt");
    std::fs::rename(synced.dir.path().join(AWAY[0]), &moved).unwrap();
    synced.take_away();
    synced.link();
    synced.swept();
    assert_eq!(id_at(&synced.folder, "moved.txt"), item);
    assert_eq!(synced.held(), AWAY[1..]);
}

#[test]
fn a_person_settles_the_files_held_for_a_link() {
    let mut synced = Synced::new(false);
    synced.take_away();
    synced.link();
    synced.swept();
    let trash = [AWAY[0].to_string()];
    let settled = synced.folder.settle_held(&trash, Settle::Trash).unwrap();
    assert_eq!(settled.trashed, trash, "{settled:?}");
    let keep = [AWAY[1].to_string()];
    let settle = Settle::Keep { write_back: false };
    let settled = synced.folder.settle_held(&keep, settle).unwrap();
    assert_eq!(settled.kept, keep, "{settled:?}");
    assert_eq!(deletes_queued(&synced.folder).len(), 1);
    synced.swept();
    assert_eq!(synced.held(), [AWAY[2]]);
}

#[test]
fn held_files_do_not_count_toward_the_removal_pause() {
    let mut synced = Synced::new(false);
    synced.take_away();
    synced.link();
    for at in 0..12 {
        std::fs::remove_file(synced.dir.path().join(format!("n{at:02}.txt"))).unwrap();
    }
    let report = synced.swept();
    assert_eq!((report.paused, report.deleted), (12, 0), "{report:?}");
    let confirmed = synced.folder.confirm().unwrap();
    assert_eq!(confirmed.deleted, 12, "{confirmed:?}");
    assert_eq!(synced.held(), AWAY);
}

#[test]
fn a_watch_with_only_held_files_walks_no_more() {
    let names: Vec<String> = (0..12).map(|at| format!("n{at:02}.md")).collect();
    let all: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .chain(["Archive/a.md"])
        .collect();
    let (dir, folder, _server, mut passes) = watched_notes(&all);
    let outside = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let (archive, away) = (dir.path().join("Archive"), outside.path().join("Archive"));
    std::fs::rename(&archive, &away).unwrap();
    std::os::unix::fs::symlink(&away, &archive).unwrap();
    passes.touching(&folder, &[&archive]).unwrap();
    assert!(matches!(
        kept(&folder, "Archive/a.md"),
        Some(state::Kept::Unsure(_))
    ));
    past_the_grace(&folder, "Archive/a.md");
    for _ in 0..3 {
        passes.run(&folder, false).unwrap();
    }
    FILES_CAPTURED.with(std::cell::Cell::take);
    passes
        .touching(&folder, &[&dir.path().join("n01.md")])
        .unwrap();
    assert!(FILES_CAPTURED.with(std::cell::Cell::take) < 12, "it walked");

    // No event says so.
    std::fs::remove_file(&archive).unwrap();
    std::fs::rename(&away, &archive).unwrap();
    passes
        .touching(&folder, &[&dir.path().join("n01.md")])
        .unwrap();
    assert_eq!(kept(&folder, "Archive/a.md"), None);
}
