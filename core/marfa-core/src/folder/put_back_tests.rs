//! A file without a version line, moved out while a program might still write to it and moved back once one did.

use std::io::Write;
use std::path::Path;

use super::bases::{Generation, How};
use super::test_support::{ScannedDir, answered_notes_in, changed_elsewhere, scanned_folder};
use super::*;

const TEXT: &str = "a.txt";
const BYTES: &str = "archive.bin";

fn item_at(folder: &Folder, path: &str) -> String {
    state::bound_at(&folder.core.conn().unwrap(), path)
        .unwrap()
        .unwrap()
        .item_id
}

fn print(folder: &Folder, item_id: &str) -> Option<String> {
    folder
        .core
        .get(item_id)
        .unwrap()
        .and_then(|item| item.fingerprint())
}

fn kept_names(root: &Path) -> Vec<String> {
    std::fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| landing::is_reserved(Path::new(name)))
        .collect()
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

fn retained_row(folder: &Folder) -> state::Retained {
    let rows = state::retained(&folder.core.conn().unwrap()).unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    rows.into_iter().next().unwrap().unwrap()
}

fn set_retained_base(folder: &Folder, base: Option<Generation>) {
    let row = retained_row(folder);
    state::set_retained(
        &folder.core.conn().unwrap(),
        &state::Retained { base, ..row },
    )
    .unwrap();
}

fn latest(folder: &Folder, path: &str) -> Generation {
    state::bound_at(&folder.core.conn().unwrap(), path)
        .unwrap()
        .unwrap()
        .bases
        .latest()
        .unwrap()
        .clone()
}

fn program_writes(root: &Path, bytes: &[u8]) {
    let kept = kept_names(root);
    assert_eq!(kept.len(), 1, "{kept:?}");
    let mut program = std::fs::OpenOptions::new()
        .append(true)
        .open(root.join(&kept[0]))
        .unwrap();
    program.write_all(bytes).unwrap();
}

fn pulled_aside(folder: &Folder) {
    let _unknown = crate::fault::fail_on_this_thread("writers-unknown");
    folder.pull().unwrap();
}

struct Moved {
    dir: ScannedDir,
    folder: Folder,
    root: std::path::PathBuf,
    item_id: String,
    /// The fingerprint of the version the file was moved out at.
    before: Option<String>,
}

/// A `.txt` note answered at version 1, changed elsewhere to version 2, and moved out by the pull that writes version 2.
fn text_moved_out() -> Moved {
    let (dir, folder) = answered_notes_in(serde_json::json!({ "query": {} }), &[TEXT]);
    let root = dir.path().canonicalize().unwrap();
    let item_id = item_at(&folder, TEXT);
    let before = print(&folder, &item_id);
    assert!(before.is_some());
    #[cfg(target_os = "macos")]
    super::test_support::created_years_ago(&root.join(TEXT));
    changed_elsewhere(&folder, &item_id, "changed elsewhere\n");
    pulled_aside(&folder);
    assert_eq!(
        std::fs::read_to_string(root.join(TEXT)).unwrap(),
        "changed elsewhere\n"
    );
    assert_eq!(kept_names(&root).len(), 1);
    Moved {
        dir,
        folder,
        root,
        item_id,
        before,
    }
}

/// A file item answered at version 1 with bytes A, given bytes B elsewhere at version 2, and moved out by the pull that writes B.
fn file_item_moved_out() -> Moved {
    let (dir, folder) = scanned_folder();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(root.join(BYTES), [0x80_u8; 64]).unwrap();
    // A second file puts bytes B in the copy's store for the pull to write.
    std::fs::write(root.join("other.bin"), [0x81_u8; 64]).unwrap();
    assert_eq!(folder.scan().unwrap().created, 2);
    let item_id = super::test_support::landed(&folder, BYTES);
    super::test_support::landed(&folder, "other.bin");
    folder
        .core
        .conn()
        .unwrap()
        .execute("DELETE FROM queue", [])
        .unwrap();
    let before = print(&folder, &item_id);
    assert!(before.is_some());
    folder
        .core
        .conn()
        .unwrap()
        .execute(
            "UPDATE items SET version = version + 1,
                   properties = json_set(properties, '$.blob_ref', ?2)
                 WHERE id = ?1",
            [&item_id, &crate::blob::name_of(&[0x81_u8; 64])],
        )
        .unwrap();
    pulled_aside(&folder);
    assert_eq!(std::fs::read(root.join(BYTES)).unwrap(), [0x81_u8; 64]);
    assert_eq!(kept_names(&root).len(), 1);
    Moved {
        dir,
        folder,
        root,
        item_id,
        before,
    }
}

#[test]
fn a_file_moved_out_keeps_its_records_generation_apart_from_what_the_pull_records() {
    for (label, moved, path) in [
        ("text", text_moved_out(), TEXT),
        ("file item", file_item_moved_out(), BYTES),
    ] {
        let base = retained_row(&moved.folder).base;
        let base = base.unwrap_or_else(|| panic!("{label}: no base kept"));
        assert_eq!(
            (base.version, &base.fingerprint),
            (1, &moved.before),
            "{label}"
        );
        let pulled = latest(&moved.folder, path);
        assert_eq!(
            (pulled.version, &pulled.fingerprint),
            (2, &print(&moved.folder, &moved.item_id)),
            "{label}: the pull's own generation"
        );
        assert_ne!(pulled.fingerprint, base.fingerprint, "{label}");
        drop(moved.dir);
    }
}

#[test]
fn a_text_note_put_back_over_a_changed_item_is_sent_as_an_edit_of_its_kept_base() {
    let moved = text_moved_out();
    program_writes(&moved.root, b"the program's line\n");

    moved.folder.scan().unwrap();

    assert!(
        std::fs::read_to_string(moved.root.join(TEXT))
            .unwrap()
            .contains("the program's line")
    );
    assert!(kept_names(&moved.root).is_empty());
    assert_eq!(
        updates(&moved.folder, &moved.item_id),
        vec![(Some(1), moved.before.clone())],
        "what the program wrote over version 1 was not sent as an edit of version 1"
    );
}

#[test]
fn a_put_back_whose_kept_base_is_the_items_current_version_is_an_exact_edit_of_it() {
    for (label, moved, path) in [
        ("text", text_moved_out(), TEXT),
        ("file item", file_item_moved_out(), BYTES),
    ] {
        let current = latest(&moved.folder, path);
        let now = print(&moved.folder, &moved.item_id);
        assert_eq!(current.fingerprint, now, "{label}");
        set_retained_base(&moved.folder, Some(current));
        program_writes(&moved.root, b"more\n");

        moved.folder.scan().unwrap();

        assert_eq!(
            updates(&moved.folder, &moved.item_id),
            vec![(Some(2), now)],
            "{label}"
        );
        let bound = state::bound_at(&moved.folder.core.conn().unwrap(), path)
            .unwrap()
            .unwrap();
        assert!(bound.held.is_none(), "{label}: {bound:?}");
        drop(moved.dir);
    }
}

#[test]
fn a_file_item_put_back_over_bytes_another_writer_gave_it_is_held_for_judging_and_not_sent() {
    let moved = file_item_moved_out();
    program_writes(&moved.root, &[0x82_u8; 8]);

    moved.folder.scan().unwrap();

    let mut held = [0x80_u8; 64].to_vec();
    held.extend([0x82_u8; 8]);
    assert_eq!(std::fs::read(moved.root.join(BYTES)).unwrap(), held);
    assert!(
        updates(&moved.folder, &moved.item_id).is_empty(),
        "what the program wrote over bytes A was sent over bytes B, which last-writer-wins drops"
    );
    let bound = state::bound_at(&moved.folder.core.conn().unwrap(), BYTES)
        .unwrap()
        .unwrap();
    assert!(bound.unproven(), "{bound:?}");
    let identified = bound.bases.identified.as_deref().unwrap();
    assert_eq!(
        (identified.version, &identified.fingerprint),
        (1, &moved.before)
    );
}

#[test]
fn a_put_back_whose_edit_meets_ancestor_unavailable_is_held_and_nothing_is_written_over_it() {
    let moved = text_moved_out();
    program_writes(&moved.root, b"the program's line\n");
    moved.folder.scan().unwrap();
    let queued = moved
        .folder
        .core
        .queue()
        .unwrap()
        .into_iter()
        .find(|row| row.kind == WriteKind::UpdateItem)
        .unwrap();
    let conn = moved.folder.core.conn().unwrap();
    {
        let tx = conn.unchecked_transaction().unwrap();
        crate::store::mark_sent(&tx, &queued.id).unwrap();
        crate::store::record_verdict(
            &tx,
            &queued.id,
            &crate::store::Answered {
                verdict: crate::model::Verdict::Blocked,
                reason: Some(crate::model::BlockedReason::AncestorUnavailable.as_str()),
                answer: None,
                conflicted_copy_id: None,
            },
        )
        .unwrap();
        crate::folder::hold_unproven_edit(&tx, &queued).unwrap();
        tx.commit().unwrap();
    }
    drop(conn);
    changed_elsewhere(&moved.folder, &moved.item_id, "changed again\n");

    moved.folder.pull().unwrap();
    moved.folder.scan().unwrap();

    assert!(
        std::fs::read_to_string(moved.root.join(TEXT))
            .unwrap()
            .contains("the program's line"),
        "the pull wrote over the put-back file after its base was refused"
    );
    let bound = state::bound_at(&moved.folder.core.conn().unwrap(), TEXT)
        .unwrap()
        .unwrap();
    assert!(bound.unproven(), "{bound:?}");
    assert_eq!(
        updates(&moved.folder, &moved.item_id),
        vec![(Some(1), moved.before.clone())],
        "the put-back was sent again on another version"
    );
}

#[test]
fn a_put_back_stopped_before_its_binding_is_bound_by_the_next_pass_on_its_kept_base() {
    let moved = text_moved_out();
    program_writes(&moved.root, b"the program's line\n");
    {
        let _stop = crate::fault::fail_on_this_thread("crash-after-put-back");
        let stopped =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| moved.folder.scan()));
        assert!(stopped.is_err(), "it did not stop");
    }
    assert!(
        std::fs::read_to_string(moved.root.join(TEXT))
            .unwrap()
            .contains("the program's line")
    );
    drop(moved.folder);

    let folder = Folder::open(&moved.root, None).unwrap();
    folder.scan().unwrap();

    assert_eq!(
        updates(&folder, &moved.item_id),
        vec![(Some(1), moved.before.clone())],
        "a put-back cut off before its binding was sent on the pull's version"
    );
    assert!(
        state::retained(&folder.core.conn().unwrap())
            .unwrap()
            .is_empty()
    );
    drop(moved.dir);
}

/// A put-back cut off before its binding, then written again as a new file at its path before the next pass.
fn stopped_put_back_rewritten() -> (Moved, std::fs::Metadata) {
    use std::os::unix::fs::MetadataExt;
    let moved = text_moved_out();
    program_writes(&moved.root, b"the program's line\n");
    {
        let _stop = crate::fault::fail_on_this_thread("crash-after-put-back");
        let stopped =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| moved.folder.scan()));
        assert!(stopped.is_err(), "it did not stop");
    }
    let path = moved.root.join(TEXT);
    let put_back = std::fs::metadata(&path).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    // Both files exist at once, so the new one cannot take the freed inode, as Linux would after a delete.
    let rewriting = moved.root.join("a.txt.rewriting");
    std::fs::write(&rewriting, &bytes).unwrap();
    std::fs::rename(&rewriting, &path).unwrap();
    let rewritten = std::fs::metadata(&path).unwrap();
    assert_ne!(put_back.ino(), rewritten.ino(), "the file kept its inode");
    (moved, rewritten)
}

fn held_unsent(folder: &Folder, root: &Path, item_id: &str) {
    assert!(
        updates(folder, item_id).is_empty(),
        "a put-back the folder cannot prove was sent: {:?}",
        updates(folder, item_id)
    );
    let bound = state::bound_at(&folder.core.conn().unwrap(), TEXT)
        .unwrap()
        .unwrap();
    assert!(bound.unproven(), "{bound:?}");
    assert!(
        std::fs::read_to_string(root.join(TEXT))
            .unwrap()
            .contains("the program's line")
    );
    assert!(
        state::retained(&folder.core.conn().unwrap())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_put_back_stopped_before_its_binding_and_written_again_as_a_new_file_is_held_not_sent_on_the_pull()
 {
    let (moved, _) = stopped_put_back_rewritten();
    drop(moved.folder);

    let folder = Folder::open(&moved.root, None).unwrap();
    folder.scan().unwrap();

    held_unsent(&folder, &moved.root, &moved.item_id);
    drop(moved.dir);
}

#[test]
fn a_new_file_on_the_put_backs_device_and_inode_with_another_birth_time_is_held_not_bound_as_it() {
    use std::os::unix::fs::MetadataExt;
    let (moved, rewritten) = stopped_put_back_rewritten();
    drop(moved.folder);
    let folder = Folder::open(&moved.root, None).unwrap();
    // As a new file that took the freed inode of the put-back would show.
    let mut row = retained_row(&folder);
    row.retained.read.device = rewritten.dev();
    row.retained.read.inode = rewritten.ino();
    state::set_retained(&folder.core.conn().unwrap(), &row).unwrap();

    folder.scan().unwrap();

    held_unsent(&folder, &moved.root, &moved.item_id);
    drop(moved.dir);
}

#[test]
fn a_file_the_scan_took_is_not_held_when_its_kept_file_is_deleted() {
    let moved = text_moved_out();
    let path = moved.root.join(TEXT);
    // An editor's safe save: a new inode at the path, with an edit.
    let saved = moved.root.join("a.txt.saving");
    std::fs::write(&saved, "changed elsewhere\nthe editor's line\n").unwrap();
    std::fs::rename(&saved, &path).unwrap();
    {
        let _unknown = crate::fault::fail_on_this_thread("writers-unknown");
        moved.folder.scan().unwrap();
    }
    assert_eq!(updates(&moved.folder, &moved.item_id).len(), 1);
    let kept = kept_names(&moved.root);
    assert_eq!(kept.len(), 1, "{kept:?}");
    std::fs::remove_file(moved.root.join(&kept[0])).unwrap();

    moved.folder.scan().unwrap();

    let bound = state::bound_at(&moved.folder.core.conn().unwrap(), TEXT)
        .unwrap()
        .unwrap();
    assert!(!bound.unproven(), "{bound:?}");
    assert!(
        state::retained(&moved.folder.core.conn().unwrap())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_file_moved_out_by_a_pull_stopped_after_the_swap_keeps_its_base_once_settled() {
    let (dir, folder) = answered_notes_in(serde_json::json!({ "query": {} }), &[TEXT]);
    let root = dir.path().canonicalize().unwrap();
    let item_id = item_at(&folder, TEXT);
    let before = print(&folder, &item_id);
    changed_elsewhere(&folder, &item_id, "changed elsewhere\n");
    {
        let _stop = crate::fault::fail_on_this_thread("crash-after-exchange");
        let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| folder.pull()));
        assert!(stopped.is_err(), "it did not stop");
    }
    drop(folder);

    let folder = Folder::open(&root, None).unwrap();
    {
        let _unknown = crate::fault::fail_on_this_thread("writers-unknown");
        folder.scan().unwrap();
    }
    let base = retained_row(&folder).base.expect("no base kept");
    assert_eq!((base.version, &base.fingerprint), (1, &before));
    program_writes(&root, b"the program's line\n");
    folder.scan().unwrap();

    assert_eq!(updates(&folder, &item_id), vec![(Some(1), before)]);
    drop(dir);
}

#[test]
fn a_put_back_kept_with_no_base_is_held_unless_its_version_line_names_one() {
    let moved = text_moved_out();
    // A row from a release that kept no base.
    set_retained_base(&moved.folder, None);
    program_writes(&moved.root, b"the program's line\n");

    moved.folder.scan().unwrap();

    assert!(
        updates(&moved.folder, &moved.item_id).is_empty(),
        "a put-back with no base was sent on the pull's version"
    );
    let bound = state::bound_at(&moved.folder.core.conn().unwrap(), TEXT)
        .unwrap()
        .unwrap();
    assert!(bound.unproven(), "{bound:?}");
    assert!(
        std::fs::read_to_string(moved.root.join(TEXT))
            .unwrap()
            .contains("the program's line")
    );
}

#[test]
fn a_kept_base_sent_and_since_answered_is_read_as_the_answer() {
    let mut bases = super::bases::Bases::fresh();
    bases.add_written(
        Generation {
            bytes: Some("a".into()),
            read_back: true,
            ..Generation::written(1, Some("p1".into()), None)
        },
        super::bases::Since::Nothing,
    );
    bases.add_sent(
        Generation {
            bytes: Some("b".into()),
            ..Generation::sent("w1", 1, None, false)
        },
        Some(1),
    );
    let base = bases.read_as("b").unwrap().clone();
    assert!(matches!(base.how, How::Sent { .. }));
    assert_eq!(
        bases.put_back_from(Some(&base)),
        super::bases::PutBack::Waiting
    );
    bases.answer("w1", 2, Some("p2".into()), Default::default());
    let super::bases::PutBack::From(answered) = bases.put_back_from(Some(&base)) else {
        panic!("{bases:?}");
    };
    assert_eq!(
        (answered.version, answered.fingerprint.as_deref()),
        (2, Some("p2"))
    );
    let mut refused = super::bases::Bases::fresh();
    refused.add_sent(Generation::sent("w2", 1, None, false), None);
    let sent = refused.held[0].clone();
    refused.remove_sent("w2");
    assert_eq!(
        refused.put_back_from(Some(&sent)),
        super::bases::PutBack::Unknown
    );
}

#[test]
fn a_put_back_is_read_from_its_kept_base_past_a_placement_the_pull_left_waiting() {
    use super::bases::{Bases, Mapped, Since};
    let pulled = |version: i64, bytes: &str| Generation {
        bytes: Some(bytes.into()),
        read_back: true,
        ..Generation::written(version, Some(format!("p{version}")), None)
    };
    let mut bases = Bases::fresh();
    bases.add_written(pulled(1, "a"), Since::Nothing);
    bases.add_sent(Generation::sent("placement", 2, None, true), Some(1));
    bases.add_written(pulled(2, "b"), Since::Content);
    // The witness: before the put-back, a buffer with no line waits on the placement.
    assert_eq!(bases.for_no_line(), Mapped::Waiting);
    let base = bases.read_as("a").unwrap().clone();

    bases.add_put_back(base);

    assert!(
        matches!(bases.for_no_line(), Mapped::Identified(found) if found.version == 1 && found.put_back),
        "{bases:?}"
    );
    bases.add_sent(
        Generation::sent("the put-back's edit", 1, None, false),
        Some(4),
    );
    assert_eq!(bases.for_no_line(), Mapped::Waiting);
}

fn bytes_apart() -> std::collections::BTreeMap<String, super::bases::Apart> {
    let apart = super::bases::Apart {
        version: 1,
        fingerprint: Some("p1".into()),
        held: None,
        owed: false,
        copy: None,
    };
    [("blob_ref".to_string(), apart)].into()
}

#[test]
fn a_file_item_put_back_from_its_own_edit_answered_as_a_merge_is_checked_against_what_the_pull_wrote()
 {
    use super::bases::{Bases, Since};
    let mut bases = Bases::fresh();
    bases.add_written(
        Generation {
            bytes: Some("a".into()),
            read_back: true,
            ..Generation::written(1, Some("p1".into()), None)
        },
        Since::Nothing,
    );
    bases.add_sent(
        Generation {
            bytes: Some("ours".into()),
            ..Generation::sent("w1", 1, None, false)
        },
        Some(1),
    );
    let moved_out_at = bases.read_as("ours").unwrap().clone();
    bases.answer("w1", 2, Some("p2".into()), bytes_apart());
    let super::bases::PutBack::From(answered) = bases.put_back_from(Some(&moved_out_at)) else {
        panic!("{bases:?}");
    };
    let mut put_back = bases.clone();
    put_back.add_put_back(*answered.clone());
    let base = put_back.for_no_line();
    let super::bases::Mapped::Identified(base) = base else {
        panic!("{put_back:?}");
    };
    assert!(
        put_back.put_back_collides(base, 2, Some("p2")),
        "an answer that merged another writer's bytes was taken as proof of the device's own"
    );

    // The pull then writes the merged version: its bytes decide.
    let mut pulled = bases;
    pulled.add_written(
        Generation {
            bytes: Some("theirs".into()),
            read_back: true,
            ..Generation::written(2, Some("p2".into()), None)
        },
        Since::Content,
    );
    pulled.add_put_back(*answered.clone());
    let super::bases::Mapped::Identified(base) = pulled.for_no_line() else {
        panic!("{pulled:?}");
    };
    assert!(pulled.put_back_collides(base, 2, Some("p2")), "{pulled:?}");
    // The witness: the same put-back over bytes the pull shows are the device's own is not held.
    let mut same = pulled.clone();
    for generation in &mut same.held {
        if generation.how == How::Written && !generation.put_back && generation.version == 2 {
            generation.bytes = Some("ours".into());
        }
    }
    let super::bases::Mapped::Identified(base) = same.for_no_line() else {
        panic!("{same:?}");
    };
    assert!(!same.put_back_collides(base, 2, Some("p2")), "{same:?}");
}

#[test]
fn a_file_item_put_back_whose_base_an_answer_merged_is_held_and_not_uploaded() {
    let moved = file_item_moved_out();
    let current = latest(&moved.folder, BYTES);
    set_retained_base(
        &moved.folder,
        Some(Generation {
            how: How::Answered {
                write: "the device's own edit".into(),
                outside: false,
            },
            bytes: Some(state::hash(&[0x80_u8; 64])),
            apart: bytes_apart(),
            ..current
        }),
    );
    program_writes(&moved.root, &[0x82_u8; 8]);

    moved.folder.scan().unwrap();

    assert!(
        updates(&moved.folder, &moved.item_id).is_empty(),
        "what the program wrote was uploaded over bytes the merge kept from another writer"
    );
    let bound = state::bound_at(&moved.folder.core.conn().unwrap(), BYTES)
        .unwrap()
        .unwrap();
    assert!(bound.unproven(), "{bound:?}");
}
