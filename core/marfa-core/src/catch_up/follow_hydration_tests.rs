use super::test_support::*;
use super::*;
use crate::Server;
use crate::scripted::{Answer, Scripted, Then};
use std::sync::Arc;
use std::sync::atomic::Ordering;

#[test]
fn neither_a_catch_up_nor_a_follow_runs_on_a_hydration_that_did_not_finish() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on(
        "/events",
        vec![stream(
            vec![stream_cursor("10"), stream_live(Some("10"))],
            Then::End,
        )],
    );
    let (_dir, core) = hydrated(&server);
    {
        let conn = core.conn().unwrap();
        store::meta_set(&conn, store::META_HYDRATE_STATE, store::HYDRATE_IN_PROGRESS).unwrap();
    }
    assert_eq!(core.catch_up(), Err(CoreError::HydrationIncomplete));
    let (stop, done) = follow_for_real(&core);
    thread::sleep(MS(300));
    stop.store(true, Ordering::Relaxed);
    assert_eq!(
        done.recv_timeout(Duration::from_secs(5))
            .expect("a follow waiting for a hydration did not end when stopped"),
        Ok(FollowReport::default())
    );
    assert!(server.seen("/types").is_empty());
    // Witness: the same store, its hydration finished, reads the catalog.
    {
        let conn = core.conn().unwrap();
        store::meta_delete(&conn, store::META_HYDRATE_STATE).unwrap();
    }
    core.catch_up().unwrap();
    assert!(
        !server.seen("/types").is_empty(),
        "the catch-up read no catalog, so its absence above proves nothing"
    );
}

fn never_hydrated(server: &Scripted) -> (tempfile::TempDir, Arc<Core>) {
    use crate::scripted::copy_marker;
    unhydrated(
        server,
        vec![
            stream(vec![copy_marker("stream_cursor", "10")], Then::End),
            stream(
                vec![
                    copy_marker("stream_cursor", "10"),
                    copy_marker("stream_live", "10"),
                ],
                Then::End,
            ),
            stream(vec![created("n1", "11")], held()),
        ],
    )
}

fn unhydrated(server: &Scripted, events: Vec<Answer>) -> (tempfile::TempDir, Arc<Core>) {
    use crate::scripted::{certified, edge_types, json};
    server.on(
        "/types",
        vec![certified(crate::scripted::types(&[(NOTE, None)]))],
    );
    server.on("/edge-types", vec![certified(edge_types(&[]))]);
    server.on(
        "/keys/current",
        vec![certified(json(
            200,
            r#"{"type_permissions":{"core.note":"read"}}"#,
        ))],
    );
    server.on(
        "/items",
        vec![certified(json(200, r#"{"data":[],"next_cursor":null}"#))],
    );
    server.on("/events", events);
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(
        dir.path().join("core.sqlite"),
        Some(Server {
            url: server.url(),
            key: "k".into(),
        }),
    )
    .unwrap();
    (dir, Arc::new(core))
}

fn first_hydration_expired(
    following: bool,
) -> (
    u64,
    usize,
    Option<std::result::Result<Result<FollowReport>, RecvTimeoutError>>,
) {
    use crate::scripted::copy_marker;
    let server = Scripted::start();
    let (_dir, core) = unhydrated(
        &server,
        vec![
            stream(vec![copy_marker("stream_cursor", "10")], Then::End),
            stream(
                vec![
                    copy_marker("stream_cursor", "10"),
                    "event: catchup_too_old\ndata: {\"event_type\":\"catchup_too_old\",\"min_retained_id\":\"50\"}\n\n".into(),
                ],
                Then::End,
            ),
        ],
    );
    let follow = following.then(|| follow_for_real(&core));
    if following {
        thread::sleep(MS(300));
    }
    assert!(matches!(
        core.hydrate(&[NOTE.into()], SliceTier::Library),
        Err(CoreError::CopyExpired { .. })
    ));
    let ended = follow.map(|(stop, done)| {
        let ended = done.recv_timeout(Duration::from_secs(5));
        stop.store(true, Ordering::Relaxed);
        ended
    });
    assert_eq!(core.status().unwrap().hydration, crate::Hydration::Expired);
    let generation = reach::generation(&core.conn().unwrap()).unwrap();
    (generation, server.seen("/events").len(), ended)
}

#[test]
fn a_follow_waiting_when_its_hydration_expires_the_copy_ends_copy_expired_leaving_it() {
    let (alone, asked_alone, _) = first_hydration_expired(false);
    let (followed, asked, ended) = first_hydration_expired(true);
    assert!(
        matches!(ended, Some(Ok(Err(CoreError::CopyExpired { .. })))),
        "a follow waiting when its hydration expired the copy did not end copy_expired: {ended:?}"
    );
    // The witness: the hydration's own expiry moves the generation.
    assert!(alone > 0);
    assert_eq!(
        followed, alone,
        "the waiting follow expired the copy its hydration had expired"
    );
    assert_eq!(asked, asked_alone, "the waiting follow asked for a stream");
}

#[test]
fn a_follow_on_a_copy_never_hydrated_waits_for_its_first_hydration_then_follows() {
    let server = Scripted::start();
    let (_dir, core) = never_hydrated(&server);
    let (stop, done) = mpsc::channel();
    let (told, changes) = mpsc::channel();
    let flag = Arc::new(AtomicBool::new(false));
    {
        let (core, flag) = (Arc::clone(&core), Arc::clone(&flag));
        thread::spawn(move || {
            let _ = stop.send(core.follow(&flag, false, |change| {
                let _ = told.send(change.clone());
            }));
        });
    }
    thread::sleep(MS(400));
    assert!(
        matches!(done.try_recv(), Err(mpsc::TryRecvError::Empty)),
        "a follow on a copy that was never hydrated ended rather than waiting"
    );
    assert!(
        server.seen("/events").is_empty() && server.seen("/types").is_empty(),
        "a follow waiting for a hydration asked the server"
    );
    core.hydrate(&[NOTE.into()], SliceTier::Library).unwrap();
    let change = changes
        .recv_timeout(Duration::from_secs(5))
        .expect("the follow did not follow once the copy was hydrated");
    assert_eq!(
        (change.item_id.as_deref(), change.cursor.as_str()),
        (Some("n1"), "11")
    );
    flag.store(true, Ordering::Relaxed);
    let report = done
        .recv_timeout(Duration::from_secs(5))
        .expect("the follow did not end when stopped")
        .unwrap();
    assert_eq!((report.applied, report.cursor.as_str()), (1, "11"));
}

#[test]
fn a_follow_waiting_for_a_hydration_ends_when_stopped_having_asked_nothing() {
    let server = Scripted::start();
    let (_dir, core) = never_hydrated(&server);
    let (stop, done) = follow_for_real(&core);
    thread::sleep(MS(300));
    let asked = Instant::now();
    stop.store(true, Ordering::Relaxed);
    let ended = done
        .recv_timeout(Duration::from_secs(5))
        .expect("a follow waiting for a hydration did not end when stopped");
    assert!(asked.elapsed() < Duration::from_secs(1));
    assert_eq!(ended, Ok(FollowReport::default()));
    assert!(server.seen("/events").is_empty());
    // The witness: the same store refuses a catch-up, which does not wait.
    assert_eq!(core.catch_up(), Err(CoreError::NoCursor));
}

#[test]
fn a_second_follow_opened_before_the_first_hydration_is_refused_at_once() {
    let server = Scripted::start();
    let (_dir, core) = never_hydrated(&server);
    let (first_stop, first) = follow_for_real(&core);
    thread::sleep(MS(100));
    let (second_stop, second) = follow_for_real(&core);
    let refused = second.recv_timeout(Duration::from_secs(2));
    second_stop.store(true, Ordering::Relaxed);
    assert!(
        matches!(&refused, Ok(Err(CoreError::Invalid(message))) if message.contains("one at a time")),
        "a second follow before the first hydration was not refused at once: {refused:?}"
    );
    assert!(
        matches!(first.try_recv(), Err(mpsc::TryRecvError::Empty)),
        "the first follow ended when the second was refused"
    );
    first_stop.store(true, Ordering::Relaxed);
    assert_eq!(
        first.recv_timeout(Duration::from_secs(5)).unwrap(),
        Ok(FollowReport::default())
    );
    // The witness: with the first follow gone, a follow waits again.
    let (stop, again) = follow_for_real(&core);
    assert!(again.recv_timeout(MS(400)).is_err());
    stop.store(true, Ordering::Relaxed);
    again.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
}

#[test]
fn a_follow_that_waited_waits_on_behind_a_hydration_or_catch_up_holding_the_stream() {
    for holder in [
        crate::Mover::Hydration,
        crate::Mover::CatchUp,
        crate::Mover::Fill,
    ] {
        let server = Scripted::start();
        server.on("/types", vec![types(&[(NOTE, None)])]);
        server.on("/events", vec![stream(vec![], held())]);
        let (_dir, core) = hydrated(&server);
        {
            let conn = core.conn().unwrap();
            store::meta_set(&conn, store::META_HYDRATE_STATE, store::HYDRATE_IN_PROGRESS).unwrap();
        }
        let (stop, done) = follow_for_real(&core);
        thread::sleep(MS(300));
        let claim = core.claim_stream(holder).unwrap();
        store::meta_delete(&core.conn().unwrap(), store::META_HYDRATE_STATE).unwrap();
        assert!(
            done.recv_timeout(MS(600)).is_err(),
            "{holder:?}: a follow that waited for a hydration was refused for the stream it holds"
        );
        assert!(server.seen("/events").is_empty(), "{holder:?}");
        drop(claim);
        // The witness: let go, the stream is the follow's.
        server.wait_for("/events", 1, Duration::from_secs(5));
        stop.store(true, Ordering::Relaxed);
        done.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    }
}

#[test]
fn a_follow_on_a_copy_whose_cursor_aged_out_ends_at_once_rather_than_waiting() {
    let server = Scripted::start();
    let (_dir, core) = hydrated(&server);
    store::meta_delete(&core.conn().unwrap(), store::META_EVENT_CURSOR).unwrap();
    let generation = || reach::generation(&core.conn().unwrap()).unwrap();
    let held = generation();
    let followed = || {
        let (stop, done) = follow_for_real(&core);
        let ended = done.recv_timeout(Duration::from_secs(5));
        stop.store(true, Ordering::Relaxed);
        assert!(
            matches!(ended, Ok(Err(CoreError::CopyExpired { .. }))),
            "a follow on a copy that must hydrate again waited for a hydration: {ended:?}"
        );
    };
    followed();
    // The witness: a copy that still held its reach is expired.
    let expired = generation();
    assert_ne!(expired, held);
    followed();
    assert_eq!(
        generation(),
        expired,
        "a follow on a copy expired already expired it again"
    );
    assert!(server.seen("/events").is_empty());
}
