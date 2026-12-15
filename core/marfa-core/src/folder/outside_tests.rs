use std::path::PathBuf;
use std::time::Duration;

use super::displaced_tests::{at, object_of};
use super::landing::{Displaced as Kind, Displacement, Object};
use super::test_support::{landed, scanned_folder};
use super::*;

const TAKEN: &[u8] = b"as the server has it\n";
const SAVE: &[u8] = b"as the server has it\nthe person's edit\n";
const OUTSIDE: &str = "outside the folder";

/// A directory beside the folder's, as another folder's is.
fn beside(root: &Path) -> (tempfile::TempDir, PathBuf) {
    let other = tempfile::tempdir_in(root.join("..")).unwrap();
    let path = other.path().canonicalize().unwrap();
    (other, path)
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// A file under a fresh reserved name in `aside`. Answers the name.
fn set_aside(aside: &Path, bytes: &[u8]) -> String {
    let name = text(&landing::reserved(
        &uuid::Uuid::now_v7().simple().to_string(),
    ));
    std::fs::write(aside.join(&name), bytes).unwrap();
    name
}

fn id_of(kept: &str) -> String {
    kept[".marfa-kept-".len()..kept.len() - ".tmp".len()].into()
}

fn taken_read(path: &Path) -> Object {
    Object {
        hash: Some(state::hash(TAKEN)),
        ..object_of(path)
    }
}

/// A displacement of `Recovery.md` in `dir`, set aside as `kept` in `aside`, each named by the place the record gives it.
fn displaced_record(folder: &Folder, dir: (&Path, &str), aside: (&Path, &str), kept: &str) {
    state::set_displaced(
        &folder.core.conn().unwrap(),
        &state::Displaced {
            dir: dir.1.into(),
            dir_at: at(dir.0),
            aside: aside.1.into(),
            aside_at: at(aside.0),
            displacement: Displacement {
                id: id_of(kept),
                kind: Kind::Withdraw,
                target: "Recovery.md".into(),
                kept: kept.into(),
                ours: None,
                read: taken_read(&aside.0.join(kept)),
            },
            base: None,
        },
    )
    .unwrap();
}

/// A kept file of `Recovery.md` past its seven days, placed as `displaced_record` places it.
fn retained_record(folder: &Folder, dir: (&Path, &str), aside: (&Path, &str), kept: &str) {
    state::set_retained(
        &folder.core.conn().unwrap(),
        &state::Retained {
            dir: dir.1.into(),
            dir_at: at(dir.0),
            aside: aside.1.into(),
            aside_at: at(aside.0),
            retained: landing::Retained {
                id: id_of(kept),
                kind: Kind::Withdraw,
                target: "Recovery.md".into(),
                kept: kept.into(),
                ours: None,
                read: taken_read(&aside.0.join(kept)),
                changed: None,
                since: landing::seconds(crate::clock::system_time())
                    - landing::RETAINED_FOR
                    - 24 * 60 * 60,
                writers: Some(writers::Writers::Unknown),
            },
            base: None,
        },
    )
    .unwrap();
}

/// A kept-file record that does not read, but whose JSON places its file in `aside`.
fn unread_retained_record(folder: &Folder, dir: &str, aside: &str, kept: &str) {
    crate::store::meta_set(
        &folder.core.conn().unwrap(),
        &format!("folder_retained:{}", id_of(kept)),
        &serde_json::json!({
            "dir": dir,
            "aside": aside,
            "retained": {
                "id": id_of(kept),
                "target": "Recovery.md",
                "kept": kept,
                "read": { "hash": state::hash(TAKEN) },
            },
        })
        .to_string(),
    )
    .unwrap();
}

/// A stopped discard of the kept file `kept` in `aside`, renamed to a private name; unreadable where `readable` is not. Answers the private name.
fn discard_mark(folder: &Folder, aside: (&Path, &str), kept: &str, readable: bool) -> String {
    let private = text(&landing::reserved(
        &uuid::Uuid::now_v7().simple().to_string(),
    ));
    std::fs::rename(aside.0.join(kept), aside.0.join(&private)).unwrap();
    let conn = folder.core.conn().unwrap();
    if readable {
        state::set_discarding(
            &conn,
            &state::Discarding {
                id: id_of(kept),
                aside: aside.1.into(),
                kept: kept.into(),
                private: private.clone(),
                from: joined(aside.1, "Recovery.md"),
                left: None,
                aside_at: Some(at(aside.0)),
            },
        )
        .unwrap();
    } else {
        crate::store::meta_set(
            &conn,
            &format!("folder_discarding:{}", joined(aside.1, &private)),
            "not a mark",
        )
        .unwrap();
    }
    private
}

/// A note scanned, answered and pulled, so a pull runs against the folder's copy and changes nothing.
fn pullable(root: &Path, folder: &Folder) {
    std::fs::write(root.join("Ready.md"), "ready\n").unwrap();
    assert_eq!(folder.scan().unwrap().created, 1);
    landed(folder, "Ready.md");
    folder.pull().unwrap();
}

/// Every file under `dirs`, with its bytes, leaving out each folder's state.
fn files_under(dirs: &[&Path]) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    let mut walking: Vec<PathBuf> = dirs.iter().map(|dir| dir.to_path_buf()).collect();
    while let Some(dir) = walking.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries {
            let entry = entry.unwrap();
            if entry.file_name() == std::ffi::OsStr::new(STATE_DIR) {
                continue;
            }
            if entry.file_type().unwrap().is_dir() {
                walking.push(entry.path());
            } else {
                found.push((entry.path(), std::fs::read(entry.path()).unwrap()));
            }
        }
    }
    found.sort();
    found
}

/// The keys of every recovery record in the store.
fn records(folder: &Folder) -> Vec<String> {
    records_in(&folder.core.conn().unwrap())
}

fn records_in(conn: &rusqlite::Connection) -> Vec<String> {
    let mut statement = conn
        .prepare(
            "SELECT key FROM meta WHERE key LIKE 'folder_displaced:%' OR key LIKE 'folder_retained:%' OR key LIKE 'folder_discarding:%' ORDER BY key",
        )
        .unwrap();
    statement
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .map(|key| key.unwrap())
        .collect()
}

/// Whether `flagged` names the file at `path` as kept, with a reason that names it and says it is outside the folder.
fn reported(flagged: &[Flagged], path: &str) -> bool {
    flagged.iter().any(|flagged| {
        flagged.flag == "kept"
            && flagged.path == path
            && flagged.reason.contains(OUTSIDE)
            && flagged.reason.contains(path)
    })
}

/// Runs each pass that settles the folder's records, answering what each flagged.
fn settling_passes(folder: &Folder) -> Vec<(&'static str, Vec<Flagged>)> {
    let quick = Duration::from_millis(50);
    let scope = scoped::Scope::default();
    vec![
        ("scan", folder.scan().unwrap().flagged),
        (
            "quick pass",
            folder.scan_watching(false, quick).unwrap().flagged,
        ),
        (
            "scoped pass",
            folder
                .scan_watching_within(false, quick, scoped::Reading::Named(&scope))
                .unwrap()
                .flagged,
        ),
        (
            "full pass",
            folder.scan_watching(true, quick).unwrap().flagged,
        ),
        ("pull", folder.pull().unwrap().flagged),
    ]
}

fn reported_by_every_pass(folder: &Folder, path: &str, case: &str) {
    for (pass, flagged) in settling_passes(folder) {
        assert!(reported(&flagged, path), "{case}, {pass}: {flagged:?}");
    }
}

/// A folder with a note to pull, and a directory beside it.
fn folder_beside() -> (
    super::test_support::ScannedDir,
    Folder,
    PathBuf,
    tempfile::TempDir,
    PathBuf,
) {
    let (dir, folder) = scanned_folder();
    let root = dir.path().canonicalize().unwrap();
    pullable(&root, &folder);
    let (other_dir, other) = beside(&root);
    (dir, folder, root, other_dir, other)
}

#[test]
fn a_record_outside_the_folder_is_never_acted_on_and_is_reported_every_pass() {
    for (case, bytes) in [("a save", SAVE), ("unchanged", TAKEN)] {
        // The witness: the same record in the folder is settled, and the file put back or deleted.
        let (dir, folder) = scanned_folder();
        let root = dir.path().canonicalize().unwrap();
        let projects = root.join("Projects");
        std::fs::create_dir(&projects).unwrap();
        let kept = set_aside(&projects, bytes);
        displaced_record(
            &folder,
            (&projects, "Projects"),
            (&projects, "Projects"),
            &kept,
        );
        folder.scan().unwrap();
        assert!(!projects.join(&kept).exists(), "the witness, {case}");
        assert!(records(&folder).is_empty(), "the witness, {case}");

        let (_dir, folder, root, _other, other) = folder_beside();
        let place = text(&other);
        let kept = set_aside(&other, bytes);
        displaced_record(&folder, (&other, &place), (&other, &place), &kept);
        let files = files_under(&[&root, &other]);
        let held = records(&folder);

        reported_by_every_pass(&folder, &text(&other.join(&kept)), case);
        let _ = folder.send_only();
        reported_by_every_pass(&folder, &text(&other.join(&kept)), case);

        assert_eq!(files_under(&[&root, &other]), files, "{case}");
        assert_eq!(records(&folder), held, "{case}");
    }
}

#[test]
fn a_record_with_one_place_outside_the_folder_is_never_acted_on() {
    for (case, bytes) in [("a save", SAVE), ("unchanged", TAKEN)] {
        let (_dir, folder, root, _other, other) = folder_beside();
        let projects = root.join("Projects");
        std::fs::create_dir(&projects).unwrap();
        let outside_kept = set_aside(&other, bytes);
        displaced_record(
            &folder,
            (&projects, "Projects"),
            (&other, &text(&other)),
            &outside_kept,
        );
        let inside_kept = set_aside(&projects, bytes);
        displaced_record(
            &folder,
            (&other, &text(&other)),
            (&projects, "Projects"),
            &inside_kept,
        );
        let files = files_under(&[&root, &other]);
        let held = records(&folder);

        for (pass, flagged) in settling_passes(&folder) {
            assert!(
                reported(&flagged, &text(&other.join(&outside_kept))),
                "{case}, {pass}: {flagged:?}"
            );
            assert!(
                reported(&flagged, &format!("Projects/{inside_kept}")),
                "{case}, {pass}: {flagged:?}"
            );
        }

        assert_eq!(files_under(&[&root, &other]), files, "{case}");
        assert_eq!(records(&folder), held, "{case}");
    }
}

#[test]
fn a_replacement_directory_at_an_outside_records_path_is_never_opened() {
    for holds_the_name in [true, false] {
        let case = if holds_the_name {
            "a file under the reserved name"
        } else {
            "no file under the reserved name"
        };
        // The witness: the same record in the folder is settled, and ended where its file is not there.
        let (dir, folder) = scanned_folder();
        let root = dir.path().canonicalize().unwrap();
        let projects = root.join("Projects");
        std::fs::create_dir(&projects).unwrap();
        let kept = set_aside(&projects, SAVE);
        displaced_record(
            &folder,
            (&projects, "Projects"),
            (&projects, "Projects"),
            &kept,
        );
        if !holds_the_name {
            std::fs::remove_file(projects.join(&kept)).unwrap();
        }
        folder.scan().unwrap();
        assert!(records(&folder).is_empty(), "the witness, {case}");

        let (_dir, folder, root, _other, other) = folder_beside();
        let place = text(&other);
        let kept = set_aside(&other, SAVE);
        std::fs::remove_dir_all(&other).unwrap();
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join(&kept), SAVE).unwrap();
        // The record holds the replacement's identity, as another volume's root at the path can.
        displaced_record(&folder, (&other, &place), (&other, &place), &kept);
        if !holds_the_name {
            std::fs::remove_file(other.join(&kept)).unwrap();
        }
        let files = files_under(&[&root, &other]);
        let held = records(&folder);

        reported_by_every_pass(&folder, &text(&other.join(&kept)), case);

        assert_eq!(files_under(&[&root, &other]), files, "{case}");
        assert_eq!(records(&folder), held, "{case}");
    }
}

#[test]
fn an_outside_record_is_kept_whatever_its_directory_answers() {
    // The witness: an in-folder record whose directory is gone is ended by a full pass.
    let (dir, folder) = scanned_folder();
    let root = dir.path().canonicalize().unwrap();
    let projects = root.join("Projects");
    std::fs::create_dir(&projects).unwrap();
    let kept = set_aside(&projects, SAVE);
    displaced_record(
        &folder,
        (&projects, "Projects"),
        (&projects, "Projects"),
        &kept,
    );
    std::fs::remove_dir_all(&projects).unwrap();
    folder.scan().unwrap();
    assert!(records(&folder).is_empty(), "the witness");

    for answers in ["no access", "a regular file", "nothing"] {
        let (_dir, folder, root, _other, other) = folder_beside();
        let place = text(&other);
        let kept = set_aside(&other, SAVE);
        displaced_record(&folder, (&other, &place), (&other, &place), &kept);
        let _locked = match answers {
            "no access" => Some(crate::test_folders::locked(&other, 0o000)),
            "a regular file" => {
                std::fs::remove_dir_all(&other).unwrap();
                std::fs::write(&other, "a file at the path").unwrap();
                None
            }
            _ => {
                std::fs::remove_dir_all(&other).unwrap();
                None
            }
        };
        let held = records(&folder);
        let files = files_under(&[&root]);

        for _ in 0..2 {
            reported_by_every_pass(&folder, &text(&other.join(&kept)), answers);
        }

        assert_eq!(records(&folder), held, "{answers}");
        assert_eq!(files_under(&[&root]), files, "{answers}");
        if answers == "a regular file" {
            std::fs::remove_file(&other).unwrap();
        }
    }
}

#[test]
fn a_kept_file_outside_the_folder_survives_every_door_and_discard() {
    for (case, bytes) in [("unchanged", TAKEN), ("changed", SAVE)] {
        // The witness: the same kept file in the folder goes at a scan, past its seven days, and at a discard.
        for discard in [false, true] {
            let (dir, folder) = scanned_folder();
            let root = dir.path().canonicalize().unwrap();
            let projects = root.join("Projects");
            std::fs::create_dir(&projects).unwrap();
            let kept = set_aside(&projects, bytes);
            retained_record(
                &folder,
                (&projects, "Projects"),
                (&projects, "Projects"),
                &kept,
            );
            if discard {
                folder.discard_kept().unwrap();
            } else {
                folder.scan().unwrap();
            }
            assert!(
                !projects.join(&kept).exists(),
                "the witness, {case}, {discard}"
            );
        }

        let (_dir, folder, root, _other, other) = folder_beside();
        let place = text(&other);
        let kept = set_aside(&other, bytes);
        retained_record(&folder, (&other, &place), (&other, &place), &kept);
        let path = text(&other.join(&kept));
        let files = files_under(&[&root, &other]);
        let held = records(&folder);

        reported_by_every_pass(&folder, &path, case);
        let done = folder.discard_kept().unwrap();
        assert!(done.discarded.is_empty(), "{case}: {done:?}");
        assert!(done.put_back.is_empty(), "{case}: {done:?}");
        for listed in [done.kept, folder.kept_files().unwrap()] {
            assert_eq!(listed.len(), 1, "{case}: {listed:?}");
            let file = &listed[0];
            assert_eq!(file.path, path, "{case}");
            assert_eq!(file.from, text(&other.join("Recovery.md")), "{case}");
            assert_eq!((file.writers, &file.until), ("none", &None), "{case}");
            assert!(file.reason.contains(OUTSIDE), "{case}: {}", file.reason);
        }
        reported_by_every_pass(&folder, &path, case);

        assert_eq!(files_under(&[&root, &other]), files, "{case}");
        assert_eq!(records(&folder), held, "{case}");
    }
}

#[test]
fn an_unreadable_kept_file_record_outside_the_folder_deletes_nothing() {
    // The witness: the same record in the folder is discarded where the bytes match.
    let (dir, folder) = scanned_folder();
    let root = dir.path().canonicalize().unwrap();
    let projects = root.join("Projects");
    std::fs::create_dir(&projects).unwrap();
    let kept = set_aside(&projects, TAKEN);
    unread_retained_record(&folder, "Projects", "Projects", &kept);
    assert_eq!(folder.discard_kept().unwrap().discarded.len(), 1);
    assert!(!projects.join(&kept).exists(), "the witness");

    for dir_outside in [true, false] {
        let (_dir, folder, root, _other, other) = folder_beside();
        let place = text(&other);
        let kept = if dir_outside {
            let kept = set_aside(&projects_of(&root), TAKEN);
            unread_retained_record(&folder, &place, "Projects", &kept);
            kept
        } else {
            let kept = set_aside(&other, TAKEN);
            unread_retained_record(&folder, &place, &place, &kept);
            kept
        };
        let path = if dir_outside {
            format!("Projects/{kept}")
        } else {
            text(&other.join(&kept))
        };
        let files = files_under(&[&root, &other]);
        let held = records(&folder);

        let done = folder.discard_kept().unwrap();
        assert!(done.discarded.is_empty(), "{done:?}");
        assert!(
            done.kept
                .iter()
                .any(|file| file.path == path && file.reason.contains(OUTSIDE)),
            "{done:?}"
        );
        reported_by_every_pass(&folder, &path, "unreadable");

        assert_eq!(files_under(&[&root, &other]), files);
        assert_eq!(records(&folder), held);
    }
}

fn projects_of(root: &Path) -> PathBuf {
    let projects = root.join("Projects");
    std::fs::create_dir_all(&projects).unwrap();
    projects
}

#[test]
fn a_stopped_discard_outside_the_folder_renames_nothing() {
    // The witness: the same stop in the folder is renamed back under its kept name.
    let (dir, folder) = scanned_folder();
    let root = dir.path().canonicalize().unwrap();
    let projects = projects_of(&root);
    let kept = set_aside(&projects, SAVE);
    retained_record(
        &folder,
        (&projects, "Projects"),
        (&projects, "Projects"),
        &kept,
    );
    let private = discard_mark(&folder, (&projects, "Projects"), &kept, true);
    folder.kept_files().unwrap();
    folder.scan().unwrap();
    assert!(!projects.join(&private).exists(), "the witness");

    for readable in [true, false] {
        let (_dir, folder, root, _other, other) = folder_beside();
        let place = text(&other);
        let kept = set_aside(&other, SAVE);
        retained_record(&folder, (&other, &place), (&other, &place), &kept);
        let private = discard_mark(&folder, (&other, &place), &kept, readable);
        let path = text(&other.join(&private));
        let files = files_under(&[&root, &other]);
        let held = records(&folder);

        reported_by_every_pass(&folder, &path, "mark");
        let done = folder.discard_kept().unwrap();
        let listed = folder.kept_files().unwrap();
        for listed in [&done.kept, &listed] {
            let file = listed
                .iter()
                .find(|file| file.path == path)
                .unwrap_or_else(|| panic!("{readable}: {listed:?}"));
            assert!(file.stopped_discard, "{readable}: {file:?}");
            assert!(file.until.is_none(), "{readable}: {file:?}");
            assert!(file.reason.contains(OUTSIDE), "{readable}: {file:?}");
        }
        let forgot = folder.forget_kept(std::slice::from_ref(&path)).unwrap();
        assert!(forgot.forgotten.is_empty(), "{readable}: {forgot:?}");

        assert_eq!(files_under(&[&root, &other]), files, "{readable}");
        assert_eq!(records(&folder), held, "{readable}");
    }
}

#[test]
fn an_unreadable_displaced_record_outside_the_folder_is_kept() {
    let unread = |folder: &Folder, place: &str, kept: &str| {
        crate::store::meta_set(
            &folder.core.conn().unwrap(),
            &format!("folder_displaced:{}", id_of(kept)),
            &serde_json::json!({
                "dir": place,
                "aside": place,
                "displacement": { "id": id_of(kept), "target": "Recovery.md", "kept": kept },
            })
            .to_string(),
        )
        .unwrap();
    };
    // The witness: an unreadable record in the folder is ended, as before.
    let (dir, folder) = scanned_folder();
    let root = dir.path().canonicalize().unwrap();
    let kept = set_aside(&projects_of(&root), SAVE);
    unread(&folder, "Projects", &kept);
    folder.scan().unwrap();
    assert!(records(&folder).is_empty(), "the witness");

    let (_dir, folder, root, _other, other) = folder_beside();
    let kept = set_aside(&other, SAVE);
    unread(&folder, &text(&other), &kept);
    let files = files_under(&[&root, &other]);
    let held = records(&folder);

    reported_by_every_pass(&folder, &text(&other.join(&kept)), "unreadable");

    assert_eq!(files_under(&[&root, &other]), files);
    assert_eq!(records(&folder), held);
}

#[test]
fn a_record_with_a_parent_component_is_treated_as_outside() {
    let (_dir, folder, root, _other, other) = folder_beside();
    let place = format!("../{}", other.file_name().unwrap().to_string_lossy());
    let saved = set_aside(&other, SAVE);
    displaced_record(&folder, (&other, &place), (&other, &place), &saved);
    let kept = set_aside(&other, TAKEN);
    retained_record(&folder, (&other, &place), (&other, &place), &kept);
    let files = files_under(&[&root, &other]);
    let held = records(&folder);

    for (pass, flagged) in settling_passes(&folder) {
        for name in [&saved, &kept] {
            assert!(
                reported(&flagged, &joined(&place, name)),
                "{pass}: {flagged:?}"
            );
        }
    }
    let done = folder.discard_kept().unwrap();
    assert!(done.discarded.is_empty(), "{done:?}");
    let listed = folder.kept_files().unwrap();
    assert!(
        listed
            .iter()
            .any(|file| file.path == joined(&place, &kept) && file.reason.contains(OUTSIDE)),
        "{listed:?}"
    );

    assert_eq!(files_under(&[&root, &other]), files);
    assert_eq!(records(&folder), held);
}

#[test]
fn place_dir_and_displaced_dir_refuse_places_outside_the_folder() {
    let (dir, folder) = scanned_folder();
    let root = dir.path().canonicalize().unwrap();
    let (_other, other) = beside(&root);
    let projects = projects_of(&root);
    // The witness: a place in the folder opens.
    assert!(folder.place_dir("Projects").is_ok());
    assert!(folder.displaced_dir("Projects", at(&projects)).is_ok());
    let parent = format!("../{}", other.file_name().unwrap().to_string_lossy());
    for place in [
        text(&other),
        text(&projects),
        parent,
        "Projects/../Projects".into(),
        "./Projects".into(),
    ] {
        let refused = |answer: std::io::Result<Directory>| answer.err().map(|error| error.kind());
        assert_eq!(
            refused(folder.place_dir(&place)),
            Some(std::io::ErrorKind::InvalidInput),
            "{place}"
        );
        assert_eq!(
            refused(folder.displaced_dir(&place, at(&other))),
            Some(std::io::ErrorKind::InvalidInput),
            "{place}"
        );
    }
}

#[test]
fn no_ledger_writes_a_record_outside_the_folder() {
    use landing::Ledger;
    let (dir, folder) = scanned_folder();
    let root = dir.path().canonicalize().unwrap();
    let (_other, other) = beside(&root);
    let projects = projects_of(&root);
    let kept = set_aside(&projects, TAKEN);
    let conn = folder.core.conn().unwrap();
    let displacement = Displacement {
        id: id_of(&kept),
        kind: Kind::Withdraw,
        target: "Recovery.md".into(),
        kept: kept.clone(),
        ours: None,
        read: taken_read(&projects.join(&kept)),
    };
    let retained = landing::Retained {
        id: id_of(&kept),
        kind: Kind::Withdraw,
        target: "Recovery.md".into(),
        kept: kept.clone(),
        ours: None,
        read: taken_read(&projects.join(&kept)),
        changed: None,
        since: 0,
        writers: None,
    };
    let ledger = |dir: &str, aside: &str| Rows {
        conn: &conn,
        dir: dir.into(),
        dir_at: at(&projects),
        aside: aside.into(),
        aside_at: at(&projects),
        follow: None,
    };
    // The witness: a ledger of places in the folder writes both records.
    let inside = ledger("Projects", "Projects");
    inside.record(&displacement).unwrap();
    inside.retain(&retained).unwrap();
    assert_eq!(records_in(&conn).len(), 2);
    state::clear_displaced(&conn, &displacement.id).unwrap();
    state::clear_retained(&conn, &retained.id).unwrap();

    let outside = text(&other);
    for (dir, aside) in [
        (outside.as_str(), outside.as_str()),
        ("Projects", outside.as_str()),
        (outside.as_str(), "Projects"),
        ("../Projects", "Projects"),
    ] {
        let rows = ledger(dir, aside);
        assert!(rows.record(&displacement).is_err(), "{dir}, {aside}");
        assert!(rows.retain(&retained).is_err(), "{dir}, {aside}");
        assert!(
            rows.discarding(&retained, Path::new(&kept), landing::Mark::Moving)
                .is_err(),
            "{dir}, {aside}"
        );
        assert!(records_in(&conn).is_empty(), "{dir}, {aside}");
    }
}
