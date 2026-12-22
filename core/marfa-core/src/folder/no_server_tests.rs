use super::test_support::{
    ScannedDir, answered_notes_in, changed_elsewhere, id_at, read, settled_under,
};
use super::*;

const CHANGED: &str = "from the server";

// A held item the copy changed since its file was written, and a new file whose write waits.
fn held_and_waiting() -> (ScannedDir, Folder) {
    let settings = serde_json::json!({ "query": {} });
    let (dir, folder) = answered_notes_in(settings.clone(), &["held.md"]);
    settled_under(&folder, settings);
    changed_elsewhere(&folder, &id_at(&folder, "held.md"), CHANGED);
    std::fs::write(
        dir.path().join("waiting.md"),
        "---\ntitle: waiting\n---\nbody\n",
    )
    .unwrap();
    (dir, folder)
}

fn undelivered(drained: &Drained) -> (usize, usize) {
    (drained.report.answered, drained.report.undelivered)
}

#[test]
fn a_sync_with_no_server_reports_the_waiting_write_and_writes_out_the_copy() {
    let (dir, folder) = held_and_waiting();
    let Synced::Done(synced) = folder.sync().unwrap() else {
        panic!("the sync waited for a first-sync confirmation");
    };
    assert_eq!(synced.catch_up.unwrap_err(), CoreError::NoServer);
    assert_eq!(
        undelivered(&synced.drain),
        (0, 1),
        "{:?}",
        synced.drain.report
    );
    assert!(synced.pull.is_some());
    assert!(read(dir.path(), "held.md").unwrap().contains(CHANGED));
    let queued = crate::store::queued_writes(&folder.core.conn().unwrap()).unwrap();
    assert!(!queued.is_empty() && queued.iter().all(state::unsent));
}

#[test]
fn a_send_with_no_server_reports_the_waiting_write_and_writes_no_file() {
    let (dir, folder) = held_and_waiting();
    let sent = folder.send_only().unwrap();
    assert_eq!(undelivered(&sent.drain), (0, 1), "{:?}", sent.drain.report);
    assert!(!read(dir.path(), "held.md").unwrap().contains(CHANGED));
}
