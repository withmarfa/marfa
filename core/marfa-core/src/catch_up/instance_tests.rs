use super::test_support::*;
use super::*;
use crate::scripted::{Scripted, Then, event};

#[test]
fn each_event_read_on_a_held_stream_confirms_the_instance_first() {
    let entering = |id: &str| {
        let payload = item_payload("item.updated", id, NOTE, 2);
        let read: serde_json::Value = serde_json::from_str(&payload).unwrap();
        let read = serde_json::json!({
            "item": read["item"], "metadata": read["metadata"], "listed": true
        });
        (
            event(&id[1..], "item.updated", &payload),
            crate::scripted::certified(crate::scripted::json(200, &read.to_string())),
        )
    };
    let (eleven, n11) = entering("n11");
    let (twelve, n12) = entering("n12");
    for replaced in [false, true] {
        let server = Scripted::start();
        server.on("/types", vec![types(&[(NOTE, None)])]);
        server.on(
            "/events",
            vec![stream(
                vec![eleven.clone(), twelve.clone(), stream_live(Some("12"))],
                held(),
            )],
        );
        server.on("/items/n11", vec![n11.clone()]);
        server.on("/items/n12", vec![n12.clone()]);
        let second = if replaced {
            REPLACED
        } else {
            crate::scripted::INSTANCE
        };
        server.on(
            "/",
            vec![
                crate::scripted::root(crate::scripted::INSTANCE),
                crate::scripted::root(crate::scripted::INSTANCE),
                crate::scripted::root(second),
            ],
        );
        let (_dir, core) = hydrated(&server);
        let ended = core.catch_up();
        assert_eq!(
            server.seen("/").len(),
            3,
            "replaced {replaced}: {:?}",
            server.paths()
        );
        assert_eq!(server.seen("/items/n11").len(), 1);
        if !replaced {
            // The witness: the second event's read is sent.
            assert_eq!(ended.unwrap().applied, 2);
            assert_eq!(server.seen("/items/n12").len(), 1);
            continue;
        }
        match ended {
            Err(CoreError::CopyExpired { reason, .. }) => {
                assert_eq!(reason, crate::http::INSTANCE_CHANGED);
            }
            other => panic!("another instance's event was taken: {other:?}"),
        }
        assert!(
            server.seen("/items/n12").is_empty(),
            "an id reached the instance that replaced the copy's own"
        );
        assert!(reach::expired(&core.conn().unwrap()).unwrap());
    }
}

#[test]
fn a_copy_expires_where_another_instance_answers_at_its_origin() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on(
        "/events",
        vec![stream(
            vec![stream_cursor("40"), stream_live(Some("40"))],
            Then::End,
        )],
    );
    let (_dir, core) = hydrated(&server);
    // The witness: the instance it was hydrated from catches up.
    core.catch_up().unwrap();

    let other = "00000000-0000-7000-8000-0000000000ff";
    server.on(
        "/events",
        vec![stream(
            vec![stream_cursor("40").replace(crate::scripted::INSTANCE, other)],
            Then::End,
        )],
    );
    expired(core.catch_up(), &core, "reach_invalid");
    {
        let conn = core.conn().unwrap();
        store::meta_set(&conn, reach::FENCE, crate::scripted::FENCE).unwrap();
        store::meta_set(&conn, store::META_EVENT_CURSOR, "40").unwrap();
    }
    let run = follow_on(&core, QUICK, None);
    expired(run.ended(), &core, "reach_invalid");
}

const REPLACED: &str = "00000000-0000-7000-8000-0000000000fe";

#[test]
fn a_catch_up_or_a_follow_sends_no_cursor_to_another_instance_its_root_names() {
    for following in [false, true] {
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
        // The witness: the instance the copy was built from is sent its cursor.
        core.catch_up().unwrap();
        assert_eq!(server.seen("/events").len(), 1);

        server.on("/", vec![crate::scripted::root(REPLACED)]);
        let ended = if following {
            follow_on(&core, QUICK, None).ended().map(drop)
        } else {
            core.catch_up().map(drop)
        };
        expired(ended, &core, crate::http::INSTANCE_CHANGED);
        assert_eq!(
            server.seen("/events").len(),
            1,
            "following {following}: a cursor reached another instance"
        );
    }
}

#[test]
fn a_follow_reconnecting_to_another_instance_at_its_origin_sends_it_no_cursor() {
    for replaced in [false, true] {
        let server = Scripted::start();
        server.on("/types", vec![types(&[(NOTE, None)])]);
        server.on(
            "/events",
            vec![stream(
                vec![stream_cursor("10"), stream_live(Some("10"))],
                Then::Hold {
                    keepalive: Some(MS(5)),
                    lasting: Some(MS(200)),
                },
            )],
        );
        let (_dir, core) = hydrated(&server);
        let run = follow_on(&core, QUICK, None);
        server.wait_for("/events", 1, Duration::from_secs(5));
        if !replaced {
            // The witness: a lost stream is opened again with the cursor.
            server.wait_for("/events", 2, Duration::from_secs(5));
            run.stop();
            run.ended().unwrap();
            continue;
        }
        server.on("/", vec![crate::scripted::root(REPLACED)]);
        expired(run.ended(), &core, crate::http::INSTANCE_CHANGED);
        assert_eq!(
            server.seen("/events").len(),
            1,
            "the cursor reached the instance that replaced the copy's own"
        );
    }
}

#[test]
fn a_look_at_read_only_reads_the_root_again_and_sends_no_row_id_to_another_instance() {
    for replaced in [false, true] {
        let server = Scripted::start();
        let (_dir, core) = owing_a_look(&server, Some(MS(5)), vec![a_look(true)]);
        if replaced {
            server.on(
                "/",
                vec![
                    crate::scripted::root(crate::scripted::INSTANCE),
                    crate::scripted::root(REPLACED),
                ],
            );
        }
        let run = follow_on(&core, STILL, None);
        if !replaced {
            server.wait_for("/items/bulk-get", 1, Duration::from_secs(5));
            run.stop();
            run.ended().unwrap();
            continue;
        }
        expired(run.ended(), &core, crate::http::INSTANCE_CHANGED);
        assert!(
            server.seen("/items/bulk-get").is_empty(),
            "a row id reached another instance"
        );
        assert_eq!(server.seen("/").len(), 2);
    }
}
