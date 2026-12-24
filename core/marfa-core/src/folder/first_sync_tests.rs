use super::test_support::{bound_paths, landed, queued_kinds, scanned_folder};
use super::*;
use crate::FileBudget;

const ARCHIVED: &[u8] = b"---\nstate: archived\n---\nmy words\n";

fn cached(folder: &Folder) -> u64 {
    folder.core.file_cache().unwrap().held.unwrap()
}

#[test]
fn a_new_file_whose_binding_fails_leaves_nothing_and_is_one_item_after_the_next_scan() {
    for (name, bytes, uploads, archives) in [
        ("new.bin", &[0x80_u8, 0x81][..], 1, 0),
        ("new.md", ARCHIVED, 0, 1),
    ] {
        let (dir, folder) = scanned_folder();
        std::fs::write(dir.path().join(name), bytes).unwrap();
        folder
            .core
            .conn()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER full BEFORE INSERT ON folder_files
                 BEGIN SELECT RAISE(ABORT, 'full'); END;",
            )
            .unwrap();
        folder.scan().unwrap_err();
        assert!(folder.core.queue().unwrap().is_empty(), "{name}");
        // The witness: the stopped scan had put the bytes in the cache.
        assert_eq!(cached(&folder) > 0, uploads == 1, "{name}");
        folder.core.set_file_budget(FileBudget::Bytes(0)).unwrap();
        assert_eq!(cached(&folder), 0, "{name}: bytes nothing names stayed");
        folder
            .core
            .conn()
            .unwrap()
            .execute_batch("DROP TRIGGER full")
            .unwrap();

        assert_eq!(folder.scan().unwrap().created, 1, "{name}");
        assert_eq!(folder.scan().unwrap().created, 0, "{name}");
        assert_eq!(bound_paths(&folder).len(), 1, "{name}");
        for (kind, count) in [
            (WriteKind::CreateItem, 1),
            (WriteKind::UploadBlob, uploads),
            (WriteKind::TransitionItem, archives),
        ] {
            assert_eq!(queued_kinds(&folder, kind), count, "{name} {kind:?}");
        }
        let queued = folder.core.queue().unwrap();
        let bound = state::bound_at(&folder.core.conn().unwrap(), name)
            .unwrap()
            .unwrap();
        for write in queued
            .iter()
            .filter(|write| write.kind == WriteKind::TransitionItem)
        {
            assert!(bound.writes.queued.iter().any(|kept| kept.id == write.id));
        }
    }
}

#[test]
fn a_first_sync_lists_the_cache_and_reads_the_queue_as_often_for_many_files_as_for_few() {
    let looks = |files: usize| {
        let (dir, folder) = scanned_folder();
        let names: Vec<String> = (0..files).map(|at| format!("{at}.bin")).collect();
        for name in &names {
            std::fs::write(dir.path().join(name), format!("\u{80} bytes of {name}")).unwrap();
        }
        let looked = || {
            (
                crate::blob::LISTED.with(|listed| listed.replace(0)),
                crate::files::QUEUE_READ.with(|read| read.replace(0)),
            )
        };
        looked();
        assert_eq!(folder.scan().unwrap().created, files);
        let scanned = looked();
        for name in &names {
            landed(&folder, name);
        }
        folder
            .core
            .conn()
            .unwrap()
            .execute("UPDATE queue SET verdict = 'accepted'", [])
            .unwrap();
        assert!(cached(&folder) > 0);
        looked();
        folder.pull().unwrap();
        let pulled = looked();
        assert_eq!(cached(&folder), 0, "the pull left bytes the folder holds");
        (scanned, pulled)
    };
    assert_eq!(looks(5), looks(20));
}

#[test]
fn a_scan_of_many_files_under_a_small_budget_takes_only_bytes_no_upload_names() {
    let (dir, folder) = scanned_folder();
    let add = |names: std::ops::Range<usize>| {
        for name in names {
            std::fs::write(dir.path().join(format!("{name}.bin")), [0x80, name as u8]).unwrap();
        }
    };
    add(0..6);
    assert_eq!(folder.scan().unwrap().created, 6);
    folder
        .core
        .conn()
        .unwrap()
        .execute("UPDATE queue SET verdict = 'accepted'", [])
        .unwrap();
    folder.core.set_file_budget(FileBudget::Bytes(10)).unwrap();
    // The witness: five of the six files fit, and none is named by an upload still to go.
    assert_eq!(cached(&folder), 10);

    add(6..9);
    assert_eq!(folder.scan().unwrap().created, 3);
    assert_eq!(cached(&folder), 10, "three of the old bytes made room");
    add(9..30);
    assert_eq!(folder.scan().unwrap().created, 21);
    for name in 6..30 {
        let blob = crate::blob::name_of(&[0x80, name]);
        assert!(folder.core.blob_held(&blob).unwrap(), "{name}");
    }
    assert_eq!(folder.core.trim_files().unwrap(), 0);
}
