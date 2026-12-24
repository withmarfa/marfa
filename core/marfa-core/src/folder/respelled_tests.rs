use super::test_support::{
    ScannedDir, bound_paths, deletes_queued, keeps_case_apart, landed, past_the_grace,
    queued_kinds, scanned_folder,
};
use super::*;

fn made_again(dir: &Path, old: &str, new: &str, bytes: &str) {
    std::fs::remove_file(dir.join(old)).unwrap();
    // Made as a new file elsewhere, since a rename over the old name keeps its spelling on APFS.
    let made = dir.join(STATE_DIR).join("made");
    std::fs::write(&made, bytes).unwrap();
    std::fs::rename(&made, dir.join(new)).unwrap();
}

fn synced(name: &str) -> (ScannedDir, Folder, String) {
    let (dir, folder) = scanned_folder();
    std::fs::create_dir_all(dir.path().join(name).parent().unwrap()).unwrap();
    std::fs::write(dir.path().join(name), "first words\n").unwrap();
    assert_eq!(folder.scan().unwrap().created, 1);
    let item = landed(&folder, name);
    folder.pull().unwrap();
    folder
        .core
        .conn()
        .unwrap()
        .execute("DELETE FROM queue", [])
        .unwrap();
    (dir, folder, item)
}

#[test]
fn a_file_made_again_under_another_spelling_is_its_item_where_the_volume_reads_one_name() {
    for (old, new) in [
        ("Report.pdf", "Report.pdf"),
        ("Report.PDF", "Report.pdf"),
        ("Plan.md", "plan.md"),
        ("cafe\u{301}.pdf", "caf\u{e9}.pdf"),
        ("caf\u{e9}.md", "cafe\u{301}.md"),
    ] {
        let (dir, folder, item) = synced(old);
        let apart = !dir.path().join(new).exists();
        made_again(dir.path(), old, new, "new words\n");
        let report = folder.scan().unwrap();
        if apart {
            assert_eq!(
                (report.created, report.missing),
                (1, 1),
                "{old}: {report:?}"
            );
            past_the_grace(&folder, old);
            assert_eq!(folder.scan().unwrap().trashed, [old]);
            continue;
        }
        assert_eq!(
            (report.created, report.updated),
            (0, 1),
            "{old}: {report:?}"
        );
        assert_eq!(bound_paths(&folder), [(new.to_string(), item)]);
        assert_eq!(queued_kinds(&folder, WriteKind::CreateEdge), 0);
        folder.pull().unwrap();
        assert_eq!(folder.scan().unwrap().missing, 0);
        assert!(deletes_queued(&folder).is_empty());
        let names = folder.root_dir.entries().unwrap();
        assert!(names.contains(&new.into()), "{names:?}");
        assert_eq!(names.len(), 2, "{names:?}");
    }
}

#[test]
fn files_made_again_in_a_directory_renamed_by_case_keep_their_items() {
    let (dir, folder, item) = synced("Notes/Plan.md");
    if keeps_case_apart(dir.path()) {
        return;
    }
    std::fs::remove_dir_all(dir.path().join("Notes")).unwrap();
    std::fs::create_dir(dir.path().join("notes")).unwrap();
    std::fs::write(dir.path().join("notes/plan.md"), "first words\n").unwrap();
    let report = folder.scan().unwrap();
    assert_eq!((report.created, report.missing), (0, 0), "{report:?}");
    assert_eq!(bound_paths(&folder), [("notes/plan.md".to_string(), item)]);
}

#[test]
fn of_two_bindings_whose_names_the_volume_reads_as_one_a_new_file_takes_one() {
    let (dir, folder, item) = synced("Report.PDF");
    if keeps_case_apart(dir.path()) {
        return;
    }
    std::fs::write(dir.path().join("other.pdf"), "other words\n").unwrap();
    folder.scan().unwrap();
    let other = landed(&folder, "other.pdf");
    std::fs::remove_file(dir.path().join("other.pdf")).unwrap();
    {
        let conn = folder.core.conn().unwrap();
        let bound = state::bound_at(&conn, "other.pdf").unwrap().unwrap();
        state::respell(&conn, &bound, "REPORT.PDF".into()).unwrap();
    }
    made_again(dir.path(), "Report.PDF", "report.pdf", "new words\n");
    let report = folder.scan().unwrap();
    assert_eq!((report.created, report.missing), (0, 1), "{report:?}");
    let mut bound: Vec<String> = bound_paths(&folder).into_iter().map(|(_, id)| id).collect();
    bound.sort();
    let mut both = vec![item, other];
    both.sort();
    assert_eq!(bound, both);
}
