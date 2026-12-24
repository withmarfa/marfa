use super::test_support::{
    FILES_CAPTURED, OnAnotherVolume, bound_paths, changed_elsewhere, deletes_queued, folder_with,
    id_at, kept, landed, past_the_grace, queued_kinds, scanned_folder_with, trashed_elsewhere,
    unsynced_fixtures, watched_notes,
};
use super::*;

const AWAY: [&str; 3] = ["Archive/a.md", "Archive/b.md", "Archive/deep/c.md"];

struct Synced {
    dir: test_support::ScannedDir,
    folder: Folder,
    outside: tempfile::TempDir,
    mounted: Option<(&'static str, OnAnotherVolume)>,
}

impl Synced {
    fn new(volume: Option<&'static str>) -> Synced {
        let settings = serde_json::json!({
            "query": { "types": ["core.note"] },
            "removal_threshold": { "files": 50 },
        });
        Synced::with(settings, 2, volume)
    }

    // `beside` notes on the folder's own volume, and `AWAY`, on it too or on a volume mounted at `Archive`.
    fn with(settings: Value, beside: usize, volume: Option<&'static str>) -> Synced {
        let (dir, folder) = scanned_folder_with(settings, None);
        let mut synced = Synced {
            outside: tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap(),
            dir,
            folder,
            mounted: None,
        };
        match volume {
            Some(name) => synced.mount(name),
            None => std::fs::create_dir(synced.archive()).unwrap(),
        }
        std::fs::create_dir(synced.archive().join("deep")).unwrap();
        let here: Vec<String> = (0..beside).map(|at| format!("n{at:02}.md")).collect();
        for name in here.iter().map(String::as_str).chain(AWAY) {
            synced.write(name);
        }
        synced.folder.scan().unwrap();
        for name in here.iter().map(String::as_str).chain(AWAY) {
            landed(&synced.folder, name);
        }
        synced.folder.pull().unwrap();
        synced.sql("DELETE FROM queue");
        synced
    }

    fn sql(&self, sql: &str) {
        let conn = self.folder.core.conn().unwrap();
        conn.execute_batch(sql).unwrap();
    }

    fn write(&self, name: &str) {
        std::fs::write(self.dir.path().join(name), format!("{name}\n")).unwrap();
    }

    fn remove(&self, name: &str) {
        std::fs::remove_file(self.dir.path().join(name)).unwrap();
    }

    fn rename(&self, from: &str, to: &str) {
        let dir = self.dir.path();
        std::fs::rename(dir.join(from), dir.join(to)).unwrap();
    }

    fn archive(&self) -> PathBuf {
        self.dir.path().join("Archive")
    }

    fn aside(&self, name: &str) -> PathBuf {
        self.outside.path().join(name)
    }

    // Covers what is in `Archive`, as a mount does.
    fn mount(&mut self, name: &'static str) {
        if self.archive().exists() {
            std::fs::rename(self.archive(), self.aside("covered")).unwrap();
        }
        if self.aside(name).exists() {
            std::fs::rename(self.aside(name), self.archive()).unwrap();
        } else {
            std::fs::create_dir(self.archive()).unwrap();
        }
        self.mounted = Some((name, OnAnotherVolume::at(&self.archive(), name)));
    }

    fn eject(&mut self) {
        let (name, _) = self.mounted.take().unwrap();
        std::fs::rename(self.archive(), self.aside(name)).unwrap();
        if self.aside("covered").exists() {
            std::fs::rename(self.aside("covered"), self.archive()).unwrap();
        }
    }

    fn eject_leaving_the_mount_point(&mut self) {
        self.eject();
        if !self.archive().exists() {
            std::fs::create_dir(self.archive()).unwrap();
        }
    }

    fn link(&mut self) {
        std::fs::rename(self.archive(), self.aside("moved")).unwrap();
        std::os::unix::fs::symlink(self.aside("moved"), self.archive()).unwrap();
    }

    fn unlink(&mut self) {
        std::fs::remove_file(self.archive()).unwrap();
    }

    fn put_back(&mut self) {
        if self.archive().is_symlink() {
            self.unlink();
        }
        std::fs::rename(self.aside("moved"), self.archive()).unwrap();
    }

    fn forgets_volumes(&self) {
        self.sql(
            "UPDATE folder_files SET volume = NULL;
             INSERT INTO meta (key, value) VALUES ('folder_volumes_unread', '1');",
        );
    }

    fn ignores(&self, lists: &str) {
        let conn = self.folder.core.conn().unwrap();
        conn.execute(
            "UPDATE items SET properties = json_set(properties, '$.ignore', json(?1)) WHERE id = ?2",
            [lists, &self.folder.folder],
        )
        .unwrap();
    }

    fn swept(&self) -> ScanReport {
        self.folder.scan().unwrap();
        self.sql("UPDATE folder_journal SET missing_since = '2026-01-01T00:00:00.000Z'");
        self.folder.scan().unwrap()
    }

    fn held(&self) -> Vec<String> {
        let held = self.folder.held_files().unwrap();
        held.into_iter().map(|file| file.path).collect()
    }

    fn items(&self) -> Vec<String> {
        let conn = self.folder.core.conn().unwrap();
        let mut items: Vec<String> = state::item_ids(&conn).unwrap().into_iter().collect();
        items.sort();
        items
    }
}

struct Case {
    what: &'static str,
    volume: Option<&'static str>,
    then: fn(&mut Synced),
    held: &'static [&'static str],
    trashed: &'static [&'static str],
    // Puts the files back, after which nothing is held and every item is the one it was.
    back: Option<fn(&mut Synced)>,
}

const NOTHING: &[&str] = &[];
const CARRIED: [&str; 3] = ["Archive/a.bin", "Archive/b.md", "Archive/deep/c.md"];

const CASES: &[Case] = &[
    Case {
        what: "a volume unmounted",
        volume: Some("A"),
        then: Synced::eject_leaving_the_mount_point,
        held: &AWAY,
        trashed: NOTHING,
        back: Some(|s| s.mount("A")),
    },
    Case {
        what: "a volume unmounted and its mount point gone",
        volume: Some("A"),
        then: Synced::eject,
        held: &AWAY,
        trashed: NOTHING,
        back: Some(|s| s.mount("A")),
    },
    Case {
        what: "a volume exchanged for another",
        volume: Some("A"),
        then: |s| {
            s.eject();
            s.mount("B");
        },
        held: &AWAY,
        trashed: NOTHING,
        back: Some(|s| {
            s.eject();
            s.mount("A");
        }),
    },
    Case {
        what: "a volume mounted over the files",
        volume: None,
        then: |s| s.mount("B"),
        held: &AWAY,
        trashed: NOTHING,
        back: Some(Synced::eject),
    },
    Case {
        what: "a directory now a link",
        volume: None,
        then: Synced::link,
        held: &AWAY,
        trashed: NOTHING,
        back: Some(Synced::put_back),
    },
    Case {
        what: "the link removed before the directory is back",
        volume: None,
        then: |s| {
            s.link();
            s.swept();
            s.unlink();
        },
        held: &AWAY,
        trashed: NOTHING,
        back: Some(Synced::put_back),
    },
    Case {
        what: "a file moved out before its directory became a link",
        volume: None,
        then: |s| {
            s.rename("Archive/a.md", "moved.md");
            s.link();
        },
        held: &["Archive/b.md", "Archive/deep/c.md"],
        trashed: NOTHING,
        back: Some(Synced::put_back),
    },
    Case {
        what: "a volume unmounted while the folder ignored it",
        volume: Some("A"),
        then: |s| {
            s.ignores(r#"["Archive/"]"#);
            s.swept();
            s.eject_leaving_the_mount_point();
            s.swept();
            s.ignores("[]");
        },
        held: &AWAY,
        trashed: NOTHING,
        back: Some(|s| s.mount("A")),
    },
    Case {
        what: "a file read since in an ordinary directory, then deleted",
        volume: Some("A"),
        then: |s| {
            s.eject_leaving_the_mount_point();
            for name in ["a.md", "b.md"] {
                std::fs::copy(s.aside("A").join(name), s.archive().join(name)).unwrap();
            }
            s.swept();
            s.remove("Archive/a.md");
        },
        held: &["Archive/deep/c.md"],
        trashed: &["Archive/a.md"],
        back: None,
    },
    Case {
        what: "a file made in the empty mount point, then covered",
        volume: Some("A"),
        then: |s| {
            s.eject_leaving_the_mount_point();
            s.write("Archive/new.md");
            s.swept();
            s.mount("A");
        },
        held: &["Archive/new.md"],
        trashed: NOTHING,
        back: None,
    },
    Case {
        what: "a file deleted from a volume mounted again",
        volume: Some("A"),
        then: |s| {
            s.eject();
            s.swept();
            s.mount("A");
            s.swept();
            s.remove("Archive/a.md");
        },
        held: NOTHING,
        trashed: &["Archive/a.md"],
        back: None,
    },
    Case {
        what: "a file gone from its volume while it was unmounted",
        volume: Some("A"),
        then: |s| {
            s.eject();
            s.swept();
            s.mount("A");
            s.remove("Archive/a.md");
        },
        held: &["Archive/a.md"],
        trashed: NOTHING,
        back: None,
    },
    Case {
        what: "a file deleted from a volume mounted before any scan recorded it",
        volume: Some("A"),
        then: |s| {
            s.forgets_volumes();
            s.remove("Archive/a.md");
        },
        held: NOTHING,
        trashed: &["Archive/a.md"],
        back: None,
    },
    Case {
        what: "a volume unmounted before any scan recorded it",
        volume: Some("A"),
        then: |s| {
            s.forgets_volumes();
            s.eject();
        },
        held: NOTHING,
        trashed: &AWAY,
        back: None,
    },
    Case {
        what: "a file deleted in a folder whose own volume was mounted again",
        volume: None,
        then: |s| {
            s.sql(
                "UPDATE folder_files SET identity = '7' || substr(identity, instr(identity, ':'))",
            );
            s.remove("Archive/a.md");
        },
        held: NOTHING,
        trashed: &["Archive/a.md"],
        back: None,
    },
    Case {
        what: "a carried file on a volume unmounted",
        volume: Some("A"),
        then: |s| {
            s.rename("Archive/a.md", "Archive/a.bin");
            s.swept();
            s.eject_leaving_the_mount_point();
        },
        held: &CARRIED,
        trashed: NOTHING,
        back: Some(|s| s.mount("A")),
    },
    Case {
        what: "a carried file, and the link removed before the directory is back",
        volume: None,
        then: |s| {
            s.rename("Archive/a.md", "Archive/a.bin");
            s.swept();
            s.link();
            s.swept();
            s.unlink();
        },
        held: &CARRIED,
        trashed: NOTHING,
        back: Some(Synced::put_back),
    },
];

#[test]
fn a_missing_file_is_deleted_only_where_the_place_it_was_last_read_at_can_be_read() {
    let _unsynced = unsynced_fixtures();
    let mut wrong = Vec::new();
    for case in CASES {
        let mut synced = Synced::new(case.volume);
        let before = synced.items();
        (case.then)(&mut synced);
        let report = synced.swept();
        let again = synced.swept();
        if report.trashed != case.trashed || synced.held() != case.held {
            let found = (&report.trashed, synced.held());
            wrong.push(format!("{}: (trashed, held) is {found:?}", case.what));
        } else if again.deleted != 0 || again.unsure.len() != case.held.len() {
            wrong.push(format!("{}: a later scan said {again:?}", case.what));
        }
        let Some(back) = case.back else {
            continue;
        };
        back(&mut synced);
        let report = synced.swept();
        if (report.created, report.deleted, report.directories.len()) != (0, 0, 0)
            || !synced.held().is_empty()
            || synced.items() != before
        {
            wrong.push(format!("{}: put back, {report:?}", case.what));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_scan_and_a_status_name_the_directory_a_file_is_held_for() {
    let mut synced = Synced::new(None);
    synced.link();
    let named = |directories: &[Flagged]| -> Vec<(String, &'static str)> {
        let named = directories.iter().map(|dir| (dir.path.clone(), dir.flag));
        named.collect()
    };
    for scanned in [false, true] {
        if scanned {
            let report = synced.swept();
            assert_eq!(named(&report.directories), [("Archive".into(), "away")]);
            assert_eq!(report.unsure[0].directory.as_deref(), Some("Archive"));
        }
        let status = synced.folder.status().unwrap();
        assert_eq!(named(&status.directories), [("Archive".into(), "away")]);
        let mut held = status.files.iter().filter(|file| file.status == "held");
        let file = held.next().unwrap();
        assert_eq!((file.path.as_str(), file.flag), (AWAY[0], Some("unsure")));
        assert_eq!(file.directory.as_deref(), Some("Archive"));
        assert_eq!(held.count(), 2);
    }
}

#[test]
fn a_person_settles_every_file_held_beneath_a_directory() {
    let mut synced = Synced::new(None);
    for name in ["a", "b"] {
        synced.rename(
            &format!("Archive/{name}.md"),
            &format!("Archive/{name}.bin"),
        );
    }
    synced.swept();
    synced.link();
    synced.swept();
    let named = ["Archive/deep".to_string(), "Archive/a.bin".to_string()];
    let settled = synced.folder.settle_held(&named, Settle::Trash).unwrap();
    assert_eq!(settled.trashed, [AWAY[2], CARRIED[0]], "{settled:?}");

    let write = Settle::Keep { write_back: true };
    let named = ["Archive/".to_string()];
    let refused = synced.folder.settle_held(&named, write).unwrap();
    assert_eq!((refused.kept.len(), refused.not_settled.len()), (0, 1));
    assert!(refused.not_settled[0].reason.contains("leads out"));

    let keep = Settle::Keep { write_back: false };
    let settled = synced.folder.settle_held(&named, keep).unwrap();
    assert_eq!(settled.left_in_place, ["Archive/b.bin"], "{settled:?}");
    assert_eq!(queued_kinds(&synced.folder, WriteKind::DeleteEdge), 2);
    assert_eq!(deletes_queued(&synced.folder).len(), 2);
    synced.swept();
    assert!(synced.held().is_empty());
    assert!(
        bound_paths(&synced.folder)
            .iter()
            .all(|(path, _)| !path.starts_with("Archive"))
    );

    let missing = synced
        .folder
        .settle_held(&["Archive".into()], keep)
        .unwrap();
    assert_eq!(missing.not_settled[0].reason, "its deletion is not held");
}

#[test]
fn a_pull_passes_over_the_place_of_a_kept_file_until_its_volume_is_back() {
    let mut synced = Synced::new(Some("A"));
    let before = synced.items();
    synced.eject_leaving_the_mount_point();
    synced.swept();
    let keep = Settle::Keep { write_back: false };
    synced
        .folder
        .settle_held(&["Archive".into()], keep)
        .unwrap();
    for _ in 0..2 {
        let pull = synced.folder.pull().unwrap();
        assert_eq!((pull.written, pull.moved), (0, 0), "{pull:?}");
        assert!(pull.flagged.is_empty(), "{pull:?}");
    }
    assert!(
        synced
            .folder
            .root_dir
            .child(Path::new("Archive"), false)
            .unwrap()
            .entries()
            .unwrap()
            .is_empty()
    );
    synced.mount("A");
    let report = synced.swept();
    assert_eq!(report.created, 0, "{report:?}");
    assert_eq!(synced.items(), before);

    // The witness: with the volume back and a file gone from it, the pull writes it.
    synced.eject();
    synced.swept();
    synced
        .folder
        .settle_held(&["Archive".into()], keep)
        .unwrap();
    synced.mount("A");
    synced.remove(AWAY[0]);
    synced.folder.scan().unwrap();
    assert_eq!(synced.folder.pull().unwrap().written, 1);
}

#[test]
fn an_item_binned_while_its_file_is_away_is_not_made_again() {
    let mut synced = Synced::new(Some("A"));
    let before = synced.items();
    let item = id_at(&synced.folder, AWAY[0]);
    synced.eject();
    synced.swept();
    trashed_elsewhere(&synced.folder, &item);
    synced.swept();
    synced.folder.pull().unwrap();
    synced.mount("A");
    let report = synced.swept();
    assert_eq!((report.created, synced.items()), (0, before), "{report:?}");
    assert_eq!(synced.folder.pull().unwrap().removed, 1);
    assert!(!synced.dir.path().join(AWAY[0]).exists());
}

#[test]
fn a_file_a_pull_writes_on_a_volume_is_held_once_the_volume_is_away() {
    let mut synced = Synced::new(Some("A"));
    synced.sql("UPDATE folder_files SET volume = NULL");
    let item = id_at(&synced.folder, AWAY[0]);
    changed_elsewhere(&synced.folder, &item, "new words\n");
    assert_eq!(synced.folder.pull().unwrap().rewritten, 1);
    synced.eject();
    synced.folder.scan().unwrap();
    assert_eq!(synced.held(), [AWAY[0]]);
}

#[test]
fn a_folder_with_no_other_volume_in_it_records_nothing() {
    let synced = Synced::new(None);
    synced.folder.scan().unwrap();
    let conn = synced.folder.core.conn().unwrap();
    assert!(!state::any_volume(&conn).unwrap());
}

#[test]
fn held_files_do_not_count_toward_the_removal_pause() {
    let settings = serde_json::json!({ "query": { "types": ["core.note"] } });
    let mut synced = Synced::with(settings, 20, None);
    synced.link();
    for at in 0..12 {
        synced.remove(&format!("n{at:02}.md"));
    }
    let report = synced.swept();
    assert_eq!((report.paused, report.deleted), (12, 0), "{report:?}");
    assert_eq!(report.unsure.len(), AWAY.len());
    let confirmed = synced.folder.confirm().unwrap();
    assert_eq!(confirmed.deleted, 12, "{confirmed:?}");
    assert_eq!(synced.held(), AWAY);
}

#[test]
fn a_carried_file_held_for_a_link_into_another_folder_is_moved() {
    let synced = Synced::new(None);
    synced.rename("Archive/a.md", "Archive/a.bin");
    synced.swept();
    let (other, _folder) = folder_with(
        "01a00000-0000-7000-8000-0000000000f2",
        serde_json::json!({ "query": {} }),
        None,
    );
    std::fs::rename(synced.archive(), synced.aside("between")).unwrap();
    std::os::unix::fs::symlink(other.path().join("Archive"), synced.archive()).unwrap();
    assert_eq!(synced.swept().moved_away, 0, "the witness");
    assert_eq!(synced.held(), CARRIED);
    let between = synced.aside("between");
    std::fs::rename(between.join("a.bin"), between.join("a.md")).unwrap();
    std::fs::rename(between, other.path().join("Archive")).unwrap();
    let report = synced.folder.scan().unwrap();
    assert_eq!(report.moved_away, 3, "{report:?}");
    assert!(synced.held().is_empty());
}

#[test]
fn a_watch_with_only_held_files_walks_no_more_until_their_volume_is_back() {
    let names: Vec<String> = (0..12).map(|at| format!("n{at:02}.md")).collect();
    let mut all: Vec<&str> = names.iter().map(String::as_str).collect();
    all.push("Archive/a.md");
    let (dir, folder, _server, mut passes) = watched_notes(&all);
    let outside = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let (archive, aside) = (dir.path().join("Archive"), outside.path().join("Archive"));
    let volume = OnAnotherVolume::at(&archive, "A");
    let mut quick = |touched: &Path| {
        FILES_CAPTURED.with(std::cell::Cell::take);
        passes.touching(&folder, &[touched]).unwrap();
        FILES_CAPTURED.with(std::cell::Cell::take)
    };
    let held = || kept(&folder, "Archive/a.md").is_some();
    let note = dir.path().join("n01.md");
    quick(&archive);
    assert!(
        quick(&note) > 12,
        "a pass with a volume in the folder walks"
    );

    drop(volume);
    std::fs::rename(&archive, &aside).unwrap();
    quick(&note);
    assert!(held());
    past_the_grace(&folder, "Archive/a.md");
    for _ in 0..3 {
        assert!(quick(&note) < 12, "it walked");
    }

    // No event names the directory.
    std::fs::rename(&aside, &archive).unwrap();
    let _volume = OnAnotherVolume::at(&archive, "A");
    quick(&note);
    assert!(!held());
}
