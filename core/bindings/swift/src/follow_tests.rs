use super::*;
use crate::test_support::{parsed, quiet};

#[test]
fn a_change_crosses_as_its_own_kind() {
    let change = |event, item: Option<&str>| {
        Change::from(&marfa_core::Change {
            event,
            item_id: item.map(str::to_string),
            edge_id: None,
            cursor: "11".into(),
        })
    };
    use marfa_core::ChangeEvent as E;
    assert_eq!(
        change(E::TableFilled("steps".into()), Some("item")),
        Change::TableFilled {
            item_id: "item".into(),
            table: "steps".into(),
            cursor: "11".into()
        }
    );
    assert_eq!(
        change(E::CatalogChanged, None),
        Change::CatalogChanged {
            cursor: "11".into()
        }
    );
    assert_eq!(
        change(E::ServerReachable, None),
        Change::ServerReachable {
            cursor: "11".into()
        }
    );
    assert_eq!(
        change(
            E::ServerUnreachable(marfa_core::CoreError::Network("refused".into())),
            None
        ),
        Change::ServerUnreachable {
            reason: MarfaError::Network {
                message: "refused".into()
            },
            cursor: "11".into()
        }
    );
    let report = marfa_core::DrainReport {
        answered: 2,
        held: 0,
        undelivered: 0,
        unsent: 0,
        unmade: 0,
        unavailable: None,
        limited: false,
        verdicts: Vec::new(),
        stopped: None,
        refused_by: None,
        unclaimed_sources: Vec::new(),
        retry_after_seconds: None,
    };
    assert_eq!(
        change(E::QueueDrained(report.clone()), None),
        Change::QueueDrained {
            report: drained(report).unwrap(),
            cursor: "11".into()
        }
    );
    assert_eq!(
        change(
            E::QueueNotDrained(marfa_core::CoreError::Network("refused".into())),
            None
        ),
        Change::QueueNotDrained {
            error: MarfaError::Network {
                message: "refused".into()
            },
            cursor: "11".into()
        }
    );
    // The witness: an event of the same name is an applied event.
    assert_eq!(
        change(E::Applied("catalog.changed".into()), Some("n1")),
        Change::Applied {
            event: "catalog.changed".into(),
            item_id: Some("n1".into()),
            edge_id: None,
            cursor: "11".into()
        }
    );
}

struct Told(std::sync::mpsc::Sender<Option<MarfaError>>);

impl ChangeListener for Told {
    fn changed(&self, _: Change) {}
    fn ended(&self, error: Option<MarfaError>) {
        let _ = self.0.send(error);
    }
}

#[test]
fn a_raised_stop_ends_each_long_call_with_canceled() {
    let server = quiet();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite").display().to_string();
    let core = Core::open(path, Some(server.url.clone()), Some("k".into()), None).unwrap();
    let raised = || {
        let stop = Stop::new();
        stop.raise();
        Some(stop)
    };
    let canceled = |error: MarfaError| {
        assert_eq!(error.code(), "canceled");
        matches!(error, MarfaError::Canceled { .. })
    };
    assert!(canceled(
        core.hydrate(vec!["core.note".into()], SliceTier::Library, raised())
            .unwrap_err()
    ));
    assert!(canceled(core.drain(raised()).unwrap_err()));
    // The witness: given none, the same calls run to their end.
    core.hydrate(
        vec!["core.note".into()],
        SliceTier::Library,
        Some(Stop::new()),
    )
    .unwrap();
    let CatchUpError::Failed { error, .. } = core.catch_up(raised()).unwrap_err();
    assert!(canceled(error));
    core.catch_up(None).unwrap();
    core.drain(None).unwrap();
}

struct Heard {
    changes: std::sync::mpsc::Sender<Change>,
    ended: std::sync::mpsc::Sender<Option<MarfaError>>,
}

impl ChangeListener for Heard {
    fn changed(&self, change: Change) {
        let _ = self.changes.send(change);
    }
    fn ended(&self, error: Option<MarfaError>) {
        let _ = self.ended.send(error);
    }
}

#[test]
fn a_follow_waits_for_a_first_hydration_then_follows() {
    let server = quiet();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite").display().to_string();
    let core = Core::open(path, Some(server.url.clone()), Some("k".into()), None).unwrap();
    let (changes, _heard) = std::sync::mpsc::channel();
    let (told, ended) = std::sync::mpsc::channel();
    let subscription = Arc::clone(&core).follow(
        false,
        Arc::new(Heard {
            changes,
            ended: told,
        }),
    );
    assert!(
        ended
            .recv_timeout(std::time::Duration::from_millis(400))
            .is_err(),
        "a follow on a copy never hydrated ended rather than waiting"
    );
    core.hydrate(vec!["core.note".into()], SliceTier::Library, None)
        .unwrap();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while server.streams.load(Ordering::SeqCst) == 0 {
        assert!(
            std::time::Instant::now() < until,
            "the follow never held a stream once the copy was hydrated"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    drop(subscription);
    assert_eq!(
        ended.recv_timeout(std::time::Duration::from_secs(2)),
        Ok(None)
    );
}

#[test]
fn fill_tables_answers_nil_while_a_follow_holds_the_stream_and_a_report_once_it_ends() {
    let server = quiet();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite").display().to_string();
    let core = Core::open(path, Some(server.url.clone()), Some("k".into()), None).unwrap();
    core.hydrate(vec!["core.note".into()], SliceTier::Library, None)
        .unwrap();
    // The witness: with the stream free the call answers its report.
    assert!(core.fill_tables(None).unwrap().is_some());

    let (changes, _heard) = std::sync::mpsc::channel();
    let (told, ended) = std::sync::mpsc::channel();
    let subscription = Arc::clone(&core).follow(
        false,
        Arc::new(Heard {
            changes,
            ended: told,
        }),
    );
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while server.streams.load(Ordering::SeqCst) == 0 {
        assert!(
            std::time::Instant::now() < until,
            "the follow never held a stream"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(core.fill_tables(None).unwrap(), None);

    drop(subscription);
    assert_eq!(
        ended.recv_timeout(std::time::Duration::from_secs(2)),
        Ok(None)
    );
    assert!(core.fill_tables(None).unwrap().is_some());
}

#[test]
fn a_watch_keeps_its_listener_through_a_hydration_that_takes_its_stream() {
    let server = quiet();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite").display().to_string();
    let core = Core::open(path, Some(server.url.clone()), Some("k".into()), None).unwrap();
    let (changes, _heard) = std::sync::mpsc::channel();
    let (told, ended) = std::sync::mpsc::channel();
    let subscription = Arc::clone(&core)
        .watch(
            false,
            Arc::new(Heard {
                changes,
                ended: told,
            }),
        )
        .unwrap();
    core.hydrate(vec!["core.note".into()], SliceTier::Library, None)
        .unwrap();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while server.streams.load(Ordering::SeqCst) == 0 {
        assert!(
            std::time::Instant::now() < until,
            "the watch never held a stream once the copy was hydrated"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    core.hydrate(vec!["core.note".into()], SliceTier::Library, None)
        .expect("a hydration was refused while a watch held the stream");
    assert!(
        ended
            .recv_timeout(std::time::Duration::from_millis(300))
            .is_err(),
        "a hydration ended the listener of a watch"
    );
    drop(subscription);
    assert_eq!(
        ended.recv_timeout(std::time::Duration::from_secs(2)),
        Ok(None)
    );
}

#[test]
fn a_watch_of_a_reading_handle_tells_each_save_and_a_writer_with_no_server_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite").display().to_string();
    let writer = Core::open(path.clone(), None, None, None).unwrap();
    let (changes, _heard) = std::sync::mpsc::channel();
    let (told, _ended) = std::sync::mpsc::channel();
    assert!(matches!(
        Arc::clone(&writer).watch(
            false,
            Arc::new(Heard {
                changes,
                ended: told
            })
        ),
        Err(MarfaError::NoServer { .. })
    ));
    let reader = Core::open_reader(path).unwrap();
    let (changes, heard) = std::sync::mpsc::channel();
    let (told, _ended) = std::sync::mpsc::channel();
    let _subscription = Arc::clone(&reader)
        .watch(
            false,
            Arc::new(Heard {
                changes,
                ended: told,
            }),
        )
        .unwrap();
    let before = reader.data_version().unwrap();
    writer
        .create_item(Draft {
            state: None,
            capture_latitude: None,
            capture_longitude: None,
            edges: HashMap::new(),
            r#type: "core.note".into(),
            id: None,
            properties: parsed(r#"{"title":"saved","body":"b"}"#),
            tags: Vec::new(),
            tier: None,
            source: None,
            source_id: None,
            occurred_at: None,
            base_version: None,
        })
        .unwrap();
    match heard.recv_timeout(std::time::Duration::from_secs(5)) {
        Ok(Change::Saved { data_version, .. }) => assert_ne!(data_version, before),
        other => panic!("the writer saved and the watch told {other:?}"),
    }
}

#[test]
fn a_subscription_let_go_ends_its_follow() {
    let server = quiet();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite").display().to_string();
    let core = Core::open(path, Some(server.url.clone()), Some("k".into()), None).unwrap();
    core.hydrate(vec!["core.note".into()], SliceTier::Library, None)
        .unwrap();
    let (told, ended) = std::sync::mpsc::channel();
    let subscription = Arc::clone(&core).follow(false, Arc::new(Told(told)));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while server.streams.load(Ordering::SeqCst) == 0 {
        assert!(
            std::time::Instant::now() < until,
            "the follow never held a stream"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    drop(subscription);
    assert_eq!(
        ended.recv_timeout(std::time::Duration::from_secs(2)),
        Ok(None),
        "a subscription let go left its follow holding the store"
    );
}

#[test]
fn reach_expiry_ends_subscription_once_with_typed_error() {
    let server = quiet();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite").display().to_string();
    let core = Core::open(
        path.clone(),
        Some(server.url.clone()),
        Some("k".into()),
        None,
    )
    .unwrap();
    core.hydrate(vec!["core.note".into()], SliceTier::Library, None)
        .unwrap();
    let reader = Core::open_reader(path).unwrap();
    let (told, ended) = std::sync::mpsc::channel();
    let subscription = Arc::clone(&core).follow(false, Arc::new(Told(told)));
    server.expire.store(true, Ordering::SeqCst);
    let error = ended
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    assert!(
        matches!(error, Some(MarfaError::CopyExpired { reason, .. }) if reason == "reach_changed")
    );
    assert!(matches!(
        reader.status().unwrap().hydration,
        Hydration::Expired
    ));
    assert!(matches!(
        reader.get("absent".into()),
        Err(MarfaError::HydrationIncomplete { .. })
    ));
    drop(subscription);
    assert!(
        ended
            .recv_timeout(std::time::Duration::from_millis(100))
            .is_err()
    );
}

struct Reopens {
    path: String,
    handle: std::sync::mpsc::Sender<Handle>,
}

impl ChangeListener for Reopens {
    fn changed(&self, _: Change) {}
    fn ended(&self, _: Option<MarfaError>) {
        let reopened = Core::open(self.path.clone(), None, None, None).unwrap();
        let _ = self.handle.send(reopened.held_handle());
    }
}

#[test]
fn a_follow_lets_go_of_the_store_before_it_says_it_ended() {
    let server = quiet();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite").display().to_string();
    let core = Core::open(
        path.clone(),
        Some(server.url.clone()),
        Some("k".into()),
        None,
    )
    .unwrap();
    core.hydrate(vec!["core.note".into()], SliceTier::Library, None)
        .unwrap();
    let (handle, reopened) = std::sync::mpsc::channel();
    let subscription = Arc::clone(&core).follow(false, Arc::new(Reopens { path, handle }));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while server.streams.load(Ordering::SeqCst) == 0 {
        assert!(
            std::time::Instant::now() < until,
            "the follow never held a stream"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    drop(core);
    subscription.stop();
    let handle = reopened
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("the follow never said it ended");
    assert!(
        matches!(handle, Handle::Writer),
        "a store opened again on being told the follow ended was still held by it"
    );
}

#[test]
fn a_store_opened_to_read_is_never_made_never_the_writer_and_hears_of_saves() {
    let dir = tempfile::tempdir().unwrap();
    let absent = dir.path().join("absent.sqlite");
    assert!(Core::open_reader(absent.display().to_string()).is_err());
    assert!(
        !absent.exists(),
        "a reading open made a store where there was none"
    );

    let server = quiet();
    let path = dir.path().join("core.sqlite").display().to_string();
    let writer = Core::open(path.clone(), Some(server.url), Some("k".into()), None).unwrap();
    writer
        .hydrate(vec!["core.note".into()], SliceTier::Library, None)
        .unwrap();
    let reader = Core::open_reader(path).unwrap();
    assert!(matches!(reader.held_handle(), Handle::Reader));
    let before = reader.data_version().unwrap();
    writer
        .create_item(Draft {
            state: None,
            capture_latitude: None,
            capture_longitude: None,
            edges: HashMap::new(),
            r#type: "core.note".into(),
            id: None,
            properties: parsed(r#"{"title":"saved"}"#),
            tags: Vec::new(),
            tier: None,
            source: None,
            source_id: None,
            occurred_at: None,
            base_version: None,
        })
        .unwrap();
    assert_ne!(
        reader.data_version().unwrap(),
        before,
        "the writer saved and the reader was not told"
    );
}
