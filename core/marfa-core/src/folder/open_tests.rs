use super::test_support::{scanned_folder, settled_under};
use super::*;

fn settings_now(folder: &Folder, settings: Value) {
    let conn = folder.core.conn().unwrap();
    crate::store::upsert_item(
        &conn,
        &crate::store::testing::wire_item(
            &folder.folder,
            "system.folder",
            "active",
            "2026-01-01T00:00:00Z",
            settings,
        ),
        None,
        &Default::default(),
    )
    .unwrap();
}

#[test]
fn the_copy_moves_with_the_query_it_holds() {
    let (_dir, folder) = scanned_folder();
    let base = serde_json::json!({ "query": { "types": ["core.note"] } });
    let with = |query: Value| {
        let mut settings = base.clone();
        for (key, value) in query.as_object().unwrap() {
            settings["query"][key] = value.clone();
        }
        settings
    };
    // The witness: settings the copy was built under have not moved it.
    settled_under(&folder, base.clone());
    assert!(!folder.slice_moved().unwrap());
    for (asked, moves) in [
        (with(serde_json::json!({ "state": ["active"] })), true),
        (
            with(serde_json::json!({ "filter": "tags contains \"work\"" })),
            true,
        ),
        (
            with(serde_json::json!({ "state": ["archived", "active"] })),
            false,
        ),
        (
            with(serde_json::json!({ "beneath": "01a00000-0000-7000-8000-0000000000aa" })),
            true,
        ),
    ] {
        settled_under(&folder, base.clone());
        settings_now(&folder, asked.clone());
        assert_eq!(folder.slice_moved().unwrap(), moves, "{asked}");
    }
    let work = with(serde_json::json!({ "filter": "tags contains \"work\"" }));
    settled_under(&folder, work.clone());
    assert!(!folder.slice_moved().unwrap());
    settings_now(
        &folder,
        with(serde_json::json!({ "filter": "tags contains \"home\"" })),
    );
    assert!(folder.slice_moved().unwrap());
    settings_now(&folder, base);
    assert!(
        folder.slice_moved().unwrap(),
        "widening the query did not move it"
    );
}

#[test]
fn a_folder_another_process_holds_is_refused_before_it_is_worked() {
    let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let state = dir.path().join(STATE_DIR);
    std::fs::create_dir_all(&state).unwrap();
    let holder = Core::open(state.join("core.sqlite"), None).unwrap();
    settings_file::bind(&holder, "01a00000-0000-7000-8000-000000000001").unwrap();
    assert!(
        matches!(
            Folder::open(dir.path(), None),
            Err(CoreError::ReadingHandle)
        ),
        "a second opener was handed a folder to work beside the one holding it"
    );
    assert!(working(holder).is_ok());
}

#[test]
fn a_folder_waiting_for_its_first_sync_refuses_every_step_that_writes_or_sends() {
    let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let state = dir.path().join(STATE_DIR);
    std::fs::create_dir_all(&state).unwrap();
    let core = Core::open(state.join("core.sqlite"), None).unwrap();
    settings_file::bind(&core, "01a00000-0000-7000-8000-000000000001").unwrap();
    drop(core);
    let folder = Folder::open(dir.path(), None).unwrap();
    assert!(
        !folder.awaiting_confirmation().unwrap(),
        "a store made without an add has never been asked"
    );
    folder.wait_for_confirmation().unwrap();
    assert!(folder.awaiting_confirmation().unwrap());

    assert!(matches!(folder.drain(), Err(CoreError::FirstSyncWaiting)));
    assert!(matches!(folder.pull(), Err(CoreError::FirstSyncWaiting)));
    assert!(matches!(
        folder.send_settings_edit(),
        Err(CoreError::FirstSyncWaiting)
    ));
    assert!(matches!(folder.restore(), Err(CoreError::FirstSyncWaiting)));
    let stop = AtomicBool::new(false);
    assert!(matches!(
        folder.watch(&stop, |_| Ok::<(), ()>(())),
        Err(WatchError::Core(CoreError::FirstSyncWaiting))
    ));

    // The witness: confirmed, the same calls are not refused for waiting.
    assert!(folder.confirm_first_sync().unwrap());
    assert!(!folder.confirm_first_sync().unwrap());
    assert!(!matches!(folder.pull(), Err(CoreError::FirstSyncWaiting)));
    assert!(!matches!(folder.drain(), Err(CoreError::FirstSyncWaiting)));
}

#[test]
fn a_paused_directory_refuses_every_sync_and_watch_and_reports_it_until_it_resumes() {
    let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let state = dir.path().join(STATE_DIR);
    std::fs::create_dir_all(&state).unwrap();
    let core = Core::open(state.join("core.sqlite"), None).unwrap();
    settings_file::bind(&core, "01a00000-0000-7000-8000-000000000001").unwrap();
    drop(core);
    std::fs::write(dir.path().join("note.md"), "# Note\n").unwrap();
    let folder = Folder::open(dir.path(), None).unwrap();
    let paused =
        |error: std::result::Result<(), CoreError>| matches!(error, Err(CoreError::SyncPaused));
    let stop = AtomicBool::new(false);

    // The witness: before the pause none of these is refused for it.
    assert!(!folder.is_paused().unwrap());
    assert!(!paused(folder.pull().map(drop)));

    assert!(folder.pause_sync().unwrap());
    assert!(
        !folder.pause_sync().unwrap(),
        "a second pause changes nothing"
    );
    assert!(paused(folder.sync().map(drop)));
    assert!(paused(folder.send_only().map(drop)));
    assert!(paused(folder.pull().map(drop)));
    assert!(matches!(
        folder.watch(&stop, |_| Ok::<(), ()>(())),
        Err(WatchError::Core(CoreError::SyncPaused))
    ));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("note.md")).unwrap(),
        "# Note\n",
        "the pause leaves the directory as it was"
    );
    let reported = folder.observed_health().unwrap();
    assert!(
        reported
            .problems
            .iter()
            .any(|problem| problem.code == health::Code::Paused && problem.count == 1)
    );
    assert!(Folder::paused_at(dir.path()));
    drop(folder);

    let folder = Folder::open(dir.path(), None).unwrap();
    assert!(folder.is_paused().unwrap());
    assert!(Folder::paused_at(dir.path()));

    assert!(folder.resume_sync().unwrap());
    assert!(
        !folder.resume_sync().unwrap(),
        "resuming a directory that runs changes nothing"
    );
    assert!(!paused(folder.pull().map(drop)));
    assert!(
        !folder
            .observed_health()
            .unwrap()
            .problems
            .iter()
            .any(|problem| problem.code == health::Code::Paused)
    );
    assert!(!Folder::paused_at(dir.path()));
}

#[test]
fn a_folder_reports_the_directories_it_cannot_watch_until_it_can() {
    let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let state = dir.path().join(STATE_DIR);
    std::fs::create_dir_all(&state).unwrap();
    let core = Core::open(state.join("core.sqlite"), None).unwrap();
    settings_file::bind(&core, "01a00000-0000-7000-8000-000000000001").unwrap();
    drop(core);
    let folder = Folder::open(dir.path(), None).unwrap();
    let unwatched = |folder: &Folder| {
        folder.observed_health().and_then(|snapshot| {
            snapshot
                .problems
                .iter()
                .find(|problem| problem.code == health::Code::Unwatched)
                .map(|problem| problem.count)
        })
    };

    // The witness: a folder that watches everything reports none.
    folder.health_observe(false, true, None, None, false);
    assert_eq!(unwatched(&folder), None);

    folder
        .unwatched
        .store(3, std::sync::atomic::Ordering::SeqCst);
    folder.health_observe(false, true, None, None, false);
    assert_eq!(unwatched(&folder), Some(3));

    folder
        .unwatched
        .store(0, std::sync::atomic::Ordering::SeqCst);
    folder.health_observe(false, true, None, None, false);
    assert_eq!(unwatched(&folder), None);

    folder
        .unwatched
        .store(3, std::sync::atomic::Ordering::SeqCst);
    folder.health_observe(false, true, None, None, false);
    assert_eq!(
        unwatched(&folder),
        Some(3),
        "the witness: the report says so"
    );
    drop(watch::Uncounted(&folder));
    assert_eq!(unwatched(&folder), None);
}
