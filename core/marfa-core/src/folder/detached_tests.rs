use super::test_support::{
    FILES_CAPTURED, OnAnotherVolume, changed_elsewhere, deletes_queued, folder_with, id_at, kept,
    landed, past_the_grace, queued_kinds, scanned_folder_with, trashed_elsewhere,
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

    fn mount_at_other(&mut self, name: &'static str) {
        let other = self.dir.path().join("Other");
        std::fs::rename(self.aside(name), &other).unwrap();
        self.mounted = Some((name, OnAnotherVolume::at(&other, name)));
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

    // As an upgrade leaves a store that has no record of volumes.
    fn forgets_volumes(&self) {
        self.sql("UPDATE folder_files SET volume = '\"unrecorded\"'");
    }

    fn scan_with_a_directory_unreadable(&self) {
        let private = self.dir.path().join("Private");
        std::fs::create_dir_all(&private).unwrap();
        let _locked = crate::test_folders::locked(&private, 0);
        assert!(!self.folder.scan().unwrap().swept);
    }

    fn link_file(&self, name: &str) {
        std::fs::rename(self.dir.path().join(name), self.aside("file")).unwrap();
        std::os::unix::fs::symlink(self.aside("file"), self.dir.path().join(name)).unwrap();
    }

    fn put_file_back(&self, name: &str) {
        let at = self.dir.path().join(name);
        if at.is_symlink() {
            std::fs::remove_file(&at).unwrap();
        }
        std::fs::rename(self.aside("file"), at).unwrap();
    }

    fn mount_point_is_empty(&self) -> bool {
        std::fs::read_dir(self.archive()).unwrap().next().is_none()
    }

    fn settle(&self, name: &str, settle: Settle) -> Settled {
        self.folder.settle_held(&[name.into()], settle).unwrap()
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

const UNMOUNTED: &[Case] = &[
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
        what: "a volume mounted again that cannot be read",
        volume: Some("A"),
        then: |s| {
            s.eject();
            s.swept();
            s.mount("A");
            let _locked = crate::test_folders::locked(s.archive(), 0);
            s.swept();
            let held = s.folder.held_files().unwrap();
            assert_eq!(held.len(), AWAY.len());
            assert!(
                held.iter()
                    .all(|file| file.reason == "Archive cannot be read")
            );
        },
        held: NOTHING,
        trashed: NOTHING,
        back: None,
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
];

const LINKED: &[Case] = &[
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
        what: "a file replaced by a link to where it is now",
        volume: None,
        then: |s| s.link_file(AWAY[0]),
        held: &[AWAY[0]],
        trashed: NOTHING,
        back: Some(|s| s.put_file_back(AWAY[0])),
    },
    Case {
        what: "the link in a file's place removed before the file is back",
        volume: None,
        then: |s| {
            s.link_file("n00.md");
            s.swept();
            s.remove("n00.md");
        },
        held: &["n00.md"],
        trashed: NOTHING,
        back: Some(|s| s.put_file_back("n00.md")),
    },
    Case {
        what: "links seen only by a scan that could not read the whole folder",
        volume: None,
        then: |s| {
            s.rename("Archive/a.md", "Archive/a.bin");
            s.swept();
            s.link();
            s.scan_with_a_directory_unreadable();
            s.unlink();
        },
        held: &CARRIED,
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
];

const GONE: &[Case] = &[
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
        held: NOTHING,
        trashed: &["Archive/a.md"],
        back: None,
    },
    Case {
        what: "a file gone from a volume mounted again, whose path another file took meanwhile",
        volume: Some("A"),
        then: |s| {
            s.eject_leaving_the_mount_point();
            s.swept();
            s.rename("n00.md", "Archive/a.md");
            s.swept();
            std::fs::remove_file(s.aside("A").join("a.md")).unwrap();
            s.mount("A");
        },
        held: &["Archive/a.md"],
        trashed: &["Archive/a.md"],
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
];

const UNRECORDED: &[Case] = &[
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
        what: "a volume recorded by a scan that could not read the whole folder, then unmounted",
        volume: Some("A"),
        then: |s| {
            s.forgets_volumes();
            s.scan_with_a_directory_unreadable();
            s.eject();
        },
        held: &AWAY,
        trashed: NOTHING,
        back: Some(|s| s.mount("A")),
    },
    Case {
        what: "files recorded by a scan that could not read the whole folder, then covered",
        volume: None,
        then: |s| {
            s.forgets_volumes();
            s.scan_with_a_directory_unreadable();
            s.mount("B");
        },
        held: &AWAY,
        trashed: NOTHING,
        back: Some(Synced::eject),
    },
];

const BY_ANOTHER_NAME: &[Case] = &[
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
        what: "a carried file deleted beside the volume its item was bound on",
        volume: Some("A"),
        then: |s| {
            s.rename("Archive/a.md", "a.bin");
            s.swept();
            s.remove("a.bin");
        },
        held: NOTHING,
        trashed: &["Archive/a.md"],
        back: None,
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

fn judge(cases: &[Case]) {
    let _unsynced = unsynced_fixtures();
    let mut wrong = Vec::new();
    for case in cases {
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
fn a_file_whose_volume_is_not_at_its_place_is_held() {
    judge(UNMOUNTED);
}

#[test]
fn a_file_with_a_link_on_its_path_is_held_until_it_is_back() {
    judge(LINKED);
}

#[test]
fn a_file_gone_from_a_place_that_can_be_read_is_deleted() {
    judge(GONE);
}

#[test]
fn a_file_is_held_for_a_volume_only_once_a_scan_has_read_it_there() {
    judge(UNRECORDED);
}

#[test]
fn a_carried_file_is_judged_by_the_place_it_was_last_read_at() {
    judge(BY_ANOTHER_NAME);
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
fn a_file_is_held_while_its_volume_is_mounted_above_or_below_its_old_directory() {
    const TOP: &str = "Archive";
    const DEEP: &str = "Archive/deep";
    type Mounts = &'static [(&'static str, &'static str)];
    let cases: [(Mounts, Mounts, &str, &str); 3] = [
        (
            &[(DEEP, "A")],
            &[(TOP, "A")],
            DEEP,
            "the volume last read at Archive/deep is not mounted there",
        ),
        (
            &[(TOP, "A")],
            &[(DEEP, "A")],
            TOP,
            "the volume last read at Archive is not mounted there",
        ),
        (
            &[(TOP, "A")],
            &[(TOP, "A"), (DEEP, "B")],
            DEEP,
            "another volume is mounted at Archive/deep",
        ),
    ];
    for (read, now, directory, reason) in cases {
        let synced = Synced::new(None);
        let mounted = |mounts: Mounts| -> Vec<OnAnotherVolume> {
            let at =
                |(at, name): &(&str, &str)| OnAnotherVolume::at(&synced.dir.path().join(at), name);
            mounts.iter().map(at).collect()
        };
        let before = mounted(read);
        synced.swept();
        drop(before);
        let _now = mounted(now);
        synced.remove(AWAY[2]);
        let report = synced.swept();
        assert_eq!(report.trashed, NOTHING, "{now:?}");
        let held = synced.folder.held_files().unwrap();
        let said: Vec<_> = held
            .iter()
            .map(|file| (&*file.path, file.directory.as_deref(), &*file.reason))
            .collect();
        assert_eq!(said, [(AWAY[2], Some(directory), reason)]);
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
    let settled = synced.settle(".", keep);
    assert_eq!(settled.left_in_place, ["Archive/b.bin"], "{settled:?}");
    assert_eq!(queued_kinds(&synced.folder, WriteKind::DeleteEdge), 2);
    assert_eq!(deletes_queued(&synced.folder).len(), 2);

    synced.unlink();
    synced.swept();
    assert_eq!(synced.held(), ["Archive/b.bin"]);
    let settled = synced.settle("Archive", write);
    assert_eq!(settled.kept, ["Archive/b.bin"], "{settled:?}");
    let missing = synced.settle("Archive", keep);
    assert_eq!(missing.not_settled[0].reason, "its deletion is not held");
}

#[test]
fn a_kept_file_stays_its_items_file_and_is_named_only_as_held() {
    let mut synced = Synced::new(Some("A"));
    let keep = Settle::Keep { write_back: false };
    synced.eject_leaving_the_mount_point();
    synced.swept();
    let edited = id_at(&synced.folder, AWAY[1]);
    changed_elsewhere(&synced.folder, &edited, "new words\n");
    assert_eq!(synced.settle("Archive", keep).left_in_place, AWAY);

    let report = synced.swept();
    assert!(report.unsure.is_empty() && report.directories.is_empty());
    let status = synced.folder.status().unwrap();
    assert!(status.directories.is_empty(), "{status:?}");
    assert!(status.files.iter().all(|file| file.flag != Some("unsure")));
    let held = synced.folder.held_files().unwrap();
    assert!(held.iter().all(|file| file.kept), "{held:?}");
    assert_eq!(held.len(), AWAY.len());
    let pull = synced.folder.pull().unwrap();
    assert_eq!((pull.written, pull.rewritten, pull.moved), (0, 0, 0));
    assert!(pull.flagged.is_empty(), "{pull:?}");
    assert!(synced.mount_point_is_empty());

    synced.mount("A");
    assert!(synced.held().is_empty(), "before any scan");
    synced.remove(AWAY[0]);
    let report = synced.swept();
    assert_eq!(report.created, 0, "{report:?}");
    assert_eq!(report.trashed, [AWAY[0]]);
    assert_eq!(synced.folder.pull().unwrap().rewritten, 1);
}

#[test]
fn a_file_found_gone_before_its_volume_was_unmounted_waits_for_the_volume() {
    for elsewhere in [false, true] {
        let mut synced = Synced::new(Some("A"));
        let changed = id_at(&synced.folder, AWAY[1]);
        synced.remove(AWAY[0]);
        synced.remove(AWAY[1]);
        synced.folder.scan().unwrap();
        synced.eject_leaving_the_mount_point();
        changed_elsewhere(&synced.folder, &changed, "new words\n");
        let report = synced.swept();
        assert_eq!((report.missing, report.deleted), (2, 0), "{report:?}");
        assert_eq!(synced.held(), [AWAY[2]]);
        let status = synced.folder.status().unwrap();
        let file = status.files.iter().find(|file| file.path == AWAY[0]);
        let said = file.map(|file| (file.status, file.reason.as_deref()));
        let why = "the volume last read at Archive is not mounted there";
        assert_eq!(said, Some(("waiting", Some(why))));
        let pull = synced.folder.pull().unwrap();
        assert_eq!((pull.written, pull.rewritten), (0, 0), "{pull:?}");
        assert!(synced.mount_point_is_empty());

        if elsewhere {
            synced.mount_at_other("A");
        } else {
            synced.mount("A");
        }
        let report = synced.folder.scan().unwrap();
        assert_eq!(report.trashed, [AWAY[0]], "{report:?}");
        assert_eq!(synced.folder.pull().unwrap().rewritten, 1);
        assert!(synced.dir.path().join(AWAY[1]).exists());
    }
}

#[test]
fn a_confirm_leaves_a_removal_paused_while_the_volume_is_unmounted() {
    let settings = serde_json::json!({
        "query": { "types": ["core.note"] },
        "removal_threshold": { "files": 1 },
    });
    let mut synced = Synced::with(settings, 0, Some("A"));
    for name in AWAY {
        synced.remove(name);
    }
    assert_eq!(synced.swept().paused, AWAY.len());
    synced.eject();
    let confirmed = synced.folder.confirm().unwrap();
    assert_eq!((confirmed.deleted, confirmed.unsure.len()), (0, 3));
    assert!(synced.held().is_empty(), "{confirmed:?}");
    synced.mount("A");
    assert_eq!(synced.folder.scan().unwrap().paused, AWAY.len());
    assert_eq!(synced.folder.confirm().unwrap().deleted, AWAY.len());
}

#[test]
fn a_paused_removal_goes_on_waiting_over_the_time_its_volume_is_away() {
    let settings = serde_json::json!({
        "query": { "types": ["core.note"] },
        "removal_threshold": { "files": 2 },
    });
    let mut synced = Synced::with(settings, 4, Some("A"));
    let before = synced.items();
    for name in AWAY {
        synced.remove(name);
    }
    assert_eq!(synced.swept().paused, AWAY.len());
    synced.eject_leaving_the_mount_point();
    assert_eq!(synced.swept().deleted, 0);
    synced.mount("A");
    synced.write(AWAY[0]);
    let report = synced.swept();
    assert_eq!((report.deleted, report.paused), (0, 2), "{report:?}");

    synced.eject_leaving_the_mount_point();
    let restored = synced.folder.restore().unwrap();
    assert_eq!((restored.put_back, restored.not_written_back.len()), (0, 2));
    synced.folder.pull().unwrap();
    assert!(synced.mount_point_is_empty());
    synced.mount("A");
    assert_eq!(synced.swept().deleted, 0);
    synced.folder.pull().unwrap();
    assert!(
        AWAY.iter()
            .all(|name| synced.dir.path().join(name).exists())
    );
    assert_eq!(synced.items(), before);
}

#[test]
fn a_restored_removal_is_written_onto_another_volume_mounted_at_its_place() {
    let settings = serde_json::json!({
        "query": { "types": ["core.note"] },
        "removal_threshold": { "files": 2 },
    });
    let mut synced = Synced::with(settings, 4, Some("A"));
    for name in AWAY {
        synced.remove(name);
    }
    assert_eq!(synced.swept().paused, AWAY.len());
    synced.eject_leaving_the_mount_point();
    assert_eq!(synced.folder.restore().unwrap().put_back, 0);
    synced.mount("B");
    assert_eq!(synced.folder.pull().unwrap().rewritten, AWAY.len());
    let report = synced.swept();
    assert_eq!((report.unchanged, report.missing), (7, 0), "{report:?}");
}

#[cfg(debug_assertions)]
#[test]
fn held_files_kept_to_be_written_back_are_written_while_their_volume_is_away() {
    let keep = Settle::Keep { write_back: true };
    for stopped in [false, true] {
        let mut synced = Synced::new(Some("A"));
        let before = synced.items();
        synced.eject_leaving_the_mount_point();
        synced.swept();
        assert_eq!(synced.held(), AWAY);
        if stopped {
            // SAFETY: nextest gives each test a process of its own, and this one has started no other thread.
            unsafe { std::env::set_var("MARFA_TEST_FAULT", "put-back-pull") };
            let settled = synced.folder.settle_held(&["Archive".into()], keep);
            // SAFETY: as above.
            unsafe { std::env::remove_var("MARFA_TEST_FAULT") };
            assert!(settled.is_err(), "{settled:?}");
            assert_eq!(synced.folder.pull().unwrap().rewritten, AWAY.len());
        } else {
            assert_eq!(synced.settle("Archive", keep).written_back, AWAY);
        }
        assert!(
            AWAY.iter()
                .all(|name| synced.dir.path().join(name).exists())
        );
        let report = synced.swept();
        assert_eq!((report.unchanged, report.missing), (5, 0), "{report:?}");

        // The volume covers what was written, with its own files as they were.
        synced.mount("A");
        let report = synced.swept();
        assert_eq!((report.created, report.deleted), (0, 0), "{report:?}");
        assert!(synced.held().is_empty());
        assert_eq!(synced.items(), before);
    }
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
