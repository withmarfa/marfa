use super::test_support::{bound_paths, queued_kinds, scanned_folder};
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
