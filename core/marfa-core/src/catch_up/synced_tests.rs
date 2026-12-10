use super::follow::{FollowAs, follow_paced};
use super::test_support::*;
use super::*;
use crate::scripted::{Scripted, Then};
use std::sync::Arc;
use std::sync::atomic::Ordering;

#[test]
fn folder_health_observation_requires_a_live_completed_follow_and_clears_on_loss() {
    for completed in [false, true] {
        let server = Scripted::start();
        server.on("/types", vec![types(&[(NOTE, None)])]);
        server.on(
            "/events",
            vec![stream(
                vec![
                    stream_cursor("10"),
                    if completed {
                        stream_live(Some("10"))
                    } else {
                        incomplete()
                    },
                ],
                Then::End,
            )],
        );
        let (_dir, core) = hydrated(&server);
        let stop = AtomicBool::new(false);
        let mut observed = Vec::new();
        follow_paced(
            &core,
            Arc::clone(core.http.as_ref().unwrap()),
            &stop,
            FollowAs {
                told_unreachable: false,
                owes_drain: false,
                drains: true,
                pace: QUICK,
            },
            &mut |_| {},
            &mut |stream| observed.push(stream.live()),
            &mut || {},
            &mut |_| stop.store(true, Ordering::SeqCst),
        )
        .unwrap();
        assert_eq!(observed.contains(&true), completed);
        assert_eq!(
            observed.last(),
            Some(&false),
            "disconnection invalidates a completed marker before the next pass"
        );
    }
}

fn synced_at(core: &Core) -> Option<String> {
    store::meta_get(&core.conn().unwrap(), store::META_SYNCED_AT).unwrap()
}

#[test]
fn a_catch_up_records_the_clocks_time_even_where_it_is_earlier_than_the_last() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on(
        "/events",
        vec![stream(
            vec![stream_cursor("10"), stream_live(Some("10"))],
            held(),
        )],
    );
    let (_dir, core) = hydrated(&server);
    let later = "2999-01-01T00:00:00.000Z";
    store::meta_set(&core.conn().unwrap(), store::META_SYNCED_AT, later).unwrap();

    core.catch_up().unwrap();

    let recorded = synced_at(&core).expect("the catch-up recorded no time");
    assert!(
        recorded.as_str() < later && recorded.starts_with('2'),
        "a clock behind the last record was refused or not believed: {recorded}"
    );
}

#[test]
fn a_follow_at_the_head_records_its_sync_at_most_once_each_synced_every() {
    let heard = |synced_every| {
        let server = Scripted::start();
        server.on("/types", vec![types(&[(NOTE, None)])]);
        server.on(
            "/events",
            vec![stream(
                vec![stream_cursor("10"), stream_live(Some("10"))],
                held(),
            )],
        );
        let (dir, core) = hydrated(&server);
        let run = follow_on(
            &core,
            Pace {
                synced_every,
                ..STILL
            },
            None,
        );
        wait_until("the follow at the head recorded no sync", || {
            synced_at(&core).is_some()
        });
        let first = synced_at(&core);
        thread::sleep(MS(60));
        let after = synced_at(&core);
        run.stop();
        run.ended().unwrap();
        drop(dir);
        (first, after)
    };

    let (first, after) = heard(Duration::from_secs(30));
    assert_eq!(
        first, after,
        "heartbeats inside synced_every each wrote a record"
    );
    // Witness: the same heartbeats, with no wait between records, move it.
    let (first, after) = heard(Duration::ZERO);
    assert!(
        after > first,
        "heartbeats at the head never moved the record"
    );
}
