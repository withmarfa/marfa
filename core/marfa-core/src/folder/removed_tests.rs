use std::time::Duration;

use serde_json::json;
use tempfile::TempDir;

use super::elsewhere::remembered_dirs;
use super::test_support::{deletes_queued, folder_over, folder_with, kept, landed, past_the_grace};
use super::*;

const A: &str = "01a00000-0000-7000-8000-000000466401";
const B: &str = "01a00000-0000-7000-8000-000000466402";
const C: &str = "01a00000-0000-7000-8000-000000466403";

fn beside_a_removed_folder(settings: Value, names: &[&str]) -> (TempDir, Folder, TempDir) {
    let (from, a) = folder_with(A, settings, None);
    let (other, b) = folder_with(B, json!({ "query": {} }), None);
    b.scan().unwrap();
    for name in names {
        let path = from.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("{name} words\n")).unwrap();
    }
    assert_eq!(a.scan().unwrap().created, names.len());
    for name in names {
        landed(&a, name);
    }
    a.peers().remember().unwrap();
    drop(b);
    Folder::remove_at(other.path()).unwrap();
    std::fs::write(other.path().join("left.txt"), "left words\n").unwrap();
    assert_eq!(remembered_dirs(&a), [other.path()]);
    (from, a, other)
}

fn stopped_counting(from: &TempDir, a: Folder, other: &TempDir) -> Folder {
    drop(a);
    let counting = Folder::stop_counting(other.path(), Duration::ZERO);
    let dirs: Vec<&Path> = counting.folders.iter().map(|at| at.dir.as_path()).collect();
    assert_eq!((dirs, counting.not_read), (vec![from.path()], vec![]));
    Folder::open(from.path(), None).unwrap()
}

fn deleted(from: &TempDir, a: &Folder, name: &str) -> ScanReport {
    std::fs::remove_file(from.path().join(name)).unwrap();
    a.scan().unwrap();
    past_the_grace(a, name);
    a.scan().unwrap()
}

fn waits_on(a: &Folder, name: &str) -> Option<Vec<PathBuf>> {
    match kept(a, name) {
        Some(state::Kept::Unsure(unsure)) if !unsure.unanswered => unsure.waits_on,
        _ => None,
    }
}

#[test]
fn a_file_missing_by_the_first_whole_pass_after_a_removal_is_held_and_a_later_delete_is_sent() {
    let (_, _registry) = registry::tests::own_registry();
    let names = ["before.txt", "early.txt", "late.txt", "last.txt"];
    let (from, a, other) = beside_a_removed_folder(json!({ "query": {} }), &names);
    let on_other = Some(vec![other.path().to_path_buf()]);
    // The witness: with no mark a delete waits, and the folder stays remembered.
    let held = deleted(&from, &a, "before.txt");
    assert!(
        held.unsure[0].reason.contains(&format!(
            "`marfa folders remove {}`",
            other.path().display()
        )),
        "{held:?}"
    );
    assert_eq!(remembered_dirs(&a), [other.path()]);

    let a = stopped_counting(&from, a, &other);
    std::fs::remove_file(from.path().join("early.txt")).unwrap();
    let first = a.scan().unwrap();
    assert!(
        first.unsure.iter().any(|file| file.path == "early.txt"),
        "a file held as the folder stops counting is not said: {first:?}"
    );
    assert_eq!(waits_on(&a, "early.txt"), on_other);
    assert!(remembered_dirs(&a).is_empty());

    past_the_grace(&a, "early.txt");
    for name in ["late.txt", "last.txt"] {
        assert_eq!(deleted(&from, &a, name).trashed, [name]);
    }
    assert_eq!(deletes_queued(&a).len(), 2);
    for name in ["before.txt", "early.txt"] {
        assert_eq!(waits_on(&a, name), on_other, "{name}");
    }
}

#[test]
fn a_file_that_waits_for_an_answer_from_the_removed_folder_is_held_for_good() {
    let (_, _registry) = registry::tests::own_registry();
    let names = ["arriving.txt", "slow.txt"];
    let (from, a, other) = beside_a_removed_folder(json!({ "query": {} }), &names);
    let a = stopped_counting(&from, a, &other);
    let on_other = vec![other.path().to_path_buf()];
    let slow = state::Unsure {
        unanswered: true,
        ..state::Unsure::on("it did not answer", on_other.clone())
    };
    for (name, waits) in [
        ("arriving.txt", state::Kept::Arriving),
        ("slow.txt", state::Kept::Unsure(slow)),
    ] {
        let conn = a.core.conn().unwrap();
        let item = state::bound_at(&conn, name).unwrap().unwrap().item_id;
        state::journal_missing(&conn, name, &item).unwrap();
        state::journal_keep(&conn, name, &item, Some(&waits)).unwrap();
    }
    a.peers().drop_removed(&mut Vec::new()).unwrap();
    for name in names {
        assert_eq!(waits_on(&a, name), Some(on_other.clone()), "{name}");
    }
}

#[test]
fn a_folder_added_again_before_the_pass_counts_again() {
    let (_, _registry) = registry::tests::own_registry();
    let (from, a, other) = beside_a_removed_folder(json!({ "query": {} }), &["held.txt"]);
    let a = stopped_counting(&from, a, &other);
    let b = folder_over(other.path(), B, json!({ "query": {} }), None);
    b.scan().unwrap();
    a.scan().unwrap();
    assert_eq!(remembered_dirs(&a), [other.path()]);
    let removed = state::list(&a.core.conn().unwrap(), state::REMOVED_FOLDERS).unwrap();
    assert!(removed.is_empty(), "the earlier removal still counts");
    assert!(deleted(&from, &a, "held.txt").trashed.is_empty());
}

#[test]
fn a_large_removal_that_waits_puts_the_end_off() {
    let (_, _registry) = registry::tests::own_registry();
    let settings = json!({ "query": {}, "removal_threshold": { "files": 1, "fraction": 0.0 } });
    let names = ["one.txt", "two.txt", "three.txt"];
    let (from, a, other) = beside_a_removed_folder(settings, &names);
    let a = stopped_counting(&from, a, &other);
    for name in ["one.txt", "two.txt"] {
        std::fs::rename(from.path().join(name), other.path().join(name)).unwrap();
    }
    assert_eq!(a.scan().unwrap().paused, 2);
    assert_eq!(remembered_dirs(&a), [other.path()]);
    for name in ["one.txt", "two.txt"] {
        std::fs::rename(other.path().join(name), from.path().join(name)).unwrap();
    }
    assert_eq!(a.scan().unwrap().paused, 0);
    assert!(remembered_dirs(&a).is_empty());
}

#[cfg(unix)]
#[test]
fn a_file_whose_volume_is_away_puts_the_end_off() {
    let (_, _registry) = registry::tests::own_registry();
    let names = ["Archive/moved.txt", "stays.txt"];
    let (from, a, other) = beside_a_removed_folder(json!({ "query": {} }), &names);
    let (archive, away) = (from.path().join("Archive"), other.path().join("away"));
    let _volume = test_support::OnAnotherVolume::at(&archive, "disk");
    a.scan().unwrap();
    let a = stopped_counting(&from, a, &other);
    std::fs::rename(&archive, &away).unwrap();
    a.scan().unwrap();
    assert_eq!(remembered_dirs(&a), [other.path()]);

    std::fs::rename(away.join("moved.txt"), other.path().join("moved.txt")).unwrap();
    std::fs::rename(&away, &archive).unwrap();
    assert!(a.scan().unwrap().trashed.is_empty());
    assert!(remembered_dirs(&a).is_empty());
    assert_eq!(waits_on(&a, names[0]), Some(vec![other.path().into()]));
}

#[test]
fn a_directory_gone_before_the_pass_is_named_for_a_forget() {
    let (_, _registry) = registry::tests::own_registry();
    let (from, a, other) = beside_a_removed_folder(json!({ "query": {} }), &["one.txt"]);
    let a = stopped_counting(&from, a, &other);
    std::fs::remove_dir_all(other.path()).unwrap();
    std::fs::remove_file(from.path().join("one.txt")).unwrap();
    let first = a.scan().unwrap();
    assert!(
        first.unsure[0].reason.contains("`folders forget` it"),
        "{first:?}"
    );
    assert!(remembered_dirs(&a).is_empty());
}

#[test]
fn a_folder_in_use_during_a_removal_goes_on_counting_until_the_command_runs_again() {
    let (_, _registry) = registry::tests::own_registry();
    let (from, a, other) = beside_a_removed_folder(json!({ "query": {} }), &["one.txt"]);
    let busy = Folder::stop_counting(other.path(), Duration::ZERO);
    assert!(busy.folders.is_empty(), "{busy:?}");
    assert_eq!(busy.not_read[0].dir, from.path());
    a.scan().unwrap();
    assert_eq!(remembered_dirs(&a), [other.path()]);
    let again = Folder::remove_at(other.path()).unwrap();
    assert!(
        matches!(&again, Removal::Unlisted { folder: None, .. }),
        "{again:?}"
    );
    let a = stopped_counting(&from, a, &other);
    a.scan().unwrap();
    assert!(remembered_dirs(&a).is_empty());
}

#[test]
fn a_removed_directory_that_is_gone_or_empty_is_left_to_a_forget() {
    let (_, _registry) = registry::tests::own_registry();
    let (_from, a, other) = beside_a_removed_folder(json!({ "query": {} }), &["one.txt"]);
    drop(a);
    std::fs::remove_dir_all(other.path()).unwrap();
    for stands in [false, true] {
        if stands {
            std::fs::create_dir(other.path()).unwrap();
        }
        let left = Folder::stop_counting(other.path(), Duration::ZERO);
        assert_eq!(
            (left.folders.len(), left.not_read.len()),
            (0, 1),
            "{left:?}"
        );
    }
}

#[test]
fn a_move_to_a_folder_that_is_left_is_found_again_and_a_delete_waits_for_that_folder_alone() {
    let (_, _registry) = registry::tests::own_registry();
    let names = ["moved.txt", "gone.txt"];
    let (from, a, other) = beside_a_removed_folder(json!({ "query": {} }), &names);
    let (third, c) = folder_with(C, json!({ "query": {} }), None);
    c.scan().unwrap();
    let a = stopped_counting(&from, a, &other);
    a.scan().unwrap();
    assert_eq!(remembered_dirs(&a), [third.path()]);
    std::fs::rename(
        from.path().join("moved.txt"),
        third.path().join("moved.txt"),
    )
    .unwrap();
    a.scan().unwrap();
    past_the_grace(&a, "moved.txt");
    deleted(&from, &a, "gone.txt");
    assert_eq!(kept(&a, "moved.txt"), Some(state::Kept::Arriving));
    assert_eq!(waits_on(&a, "gone.txt"), Some(vec![third.path().into()]));
}
