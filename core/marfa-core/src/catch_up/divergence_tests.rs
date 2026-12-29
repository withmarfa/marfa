use super::test_support::*;
use super::*;
use crate::scripted::{Scripted, Then, event};

fn eleven(whole: bool) -> String {
    let payload = item_payload("item.created", "n1", NOTE, 11);
    let payload = if whole {
        &payload
    } else {
        &payload[..payload.len() / 2]
    };
    event("11", "item.created", payload)
}

#[test]
fn an_event_that_is_not_json_ends_a_catch_up_decoding_and_keeps_the_copy() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on(
        "/events",
        vec![stream(vec![stream_cursor("11"), eleven(false)], Then::End)],
    );
    let (_dir, core) = hydrated(&server);
    match core.catch_up() {
        Err(CoreError::Decoding(message)) => {
            assert!(message.starts_with("an event the stream sent"), "{message}");
        }
        other => panic!("an event that is not JSON ended {other:?}"),
    }
    assert_eq!(stored_cursor(&core).as_deref(), Some("10"));
    assert!(!reach::expired(&core.conn().unwrap()).unwrap());

    // The witness: the whole event is applied.
    server.on(
        "/events",
        vec![stream(
            vec![stream_cursor("11"), eleven(true), stream_live(Some("11"))],
            Then::End,
        )],
    );
    core.catch_up().unwrap();
    assert_eq!(stored_cursor(&core).as_deref(), Some("11"));
}

#[test]
fn an_event_that_is_not_json_ends_a_follow_decoding_and_keeps_the_copy() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on(
        "/events",
        vec![stream(vec![stream_cursor("11"), eleven(false)], held())],
    );
    let (_dir, core) = hydrated(&server);
    let run = follow_on(&core, QUICK, None);
    match run.ended() {
        Err(CoreError::Decoding(_)) => {}
        other => panic!("an event that is not JSON ended the follow {other:?}"),
    }
    assert_eq!(stored_cursor(&core).as_deref(), Some("10"));
    assert!(!reach::expired(&core.conn().unwrap()).unwrap());

    // The witness: the whole event is applied.
    server.on(
        "/events",
        vec![stream(
            vec![stream_cursor("11"), eleven(true), stream_live(Some("11"))],
            held(),
        )],
    );
    let run = follow_on(&core, QUICK, None);
    run.change();
    run.stop();
    run.ended().unwrap();
    assert_eq!(stored_cursor(&core).as_deref(), Some("11"));
}

#[test]
fn an_event_that_is_json_and_does_not_fit_expires_the_copy() {
    let marker = |kind: &str, field: &str| {
        let mut value: serde_json::Value = serde_json::from_str(
            crate::scripted::copy_marker(kind, "11")
                .lines()
                .find_map(|line| line.strip_prefix("data: "))
                .unwrap(),
        )
        .unwrap();
        value[field] = 7.into();
        format!("event: {kind}\ndata: {value}\n\n")
    };
    let listed = |listed: serde_json::Value| {
        let mut value: serde_json::Value =
            serde_json::from_str(&item_payload("item.created", "n1", NOTE, 11)).unwrap();
        value["listed"] = listed;
        event("11", "item.created", &value.to_string())
    };
    let mut frames = vec![
        vec![stream_cursor("11"), listed("yes".into())],
        vec![stream_cursor("11"), listed(1.into())],
    ];
    for field in ["reach", "instance_id", "cursor"] {
        frames.push(vec![marker("stream_cursor", field)]);
        frames.push(vec![stream_cursor("11"), marker("stream_live", field)]);
    }
    for frames in frames {
        let server = Scripted::start();
        server.on("/types", vec![types(&[(NOTE, None)])]);
        server.on("/events", vec![stream(frames.clone(), Then::End)]);
        let (_dir, core) = hydrated(&server);
        expired(core.catch_up(), &core, "reach_invalid");
    }
}

fn cursor_ahead(requested: &str, head: &str) -> String {
    format!(
        "event: cursor_ahead\ndata: {{\"event_type\":\"cursor_ahead\",\"requested\":\"{requested}\",\"head\":\"{head}\"}}\n\n"
    )
}

#[test]
fn a_catch_up_expires_the_copy_where_the_log_ends_behind_its_cursor() {
    for frames in [
        vec![stream_cursor("9"), cursor_ahead("10", "9")],
        vec![cursor_ahead("10", "9")],
        vec![stream_live(Some("9"))],
    ] {
        let server = Scripted::start();
        server.on("/types", vec![types(&[(NOTE, None)])]);
        server.on("/events", vec![stream(frames, Then::End)]);
        let (_dir, core) = hydrated(&server);
        expired(core.catch_up(), &core, "9");
    }
    // The witness: a log whose head is the cursor is one the copy is in step with.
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
    core.catch_up().unwrap();
    assert_eq!(stored_cursor(&core).as_deref(), Some("10"));
}

#[test]
fn a_follow_expires_the_copy_where_the_log_ends_behind_its_cursor() {
    for frames in [
        vec![stream_cursor("9"), stream_live(Some("9"))],
        vec![cursor_ahead("10", "9")],
    ] {
        let server = Scripted::start();
        server.on("/types", vec![types(&[(NOTE, None)])]);
        server.on("/events", vec![stream(frames, held())]);
        let (_dir, core) = hydrated(&server);
        let run = follow_on(&core, QUICK, None);
        expired(run.ended(), &core, "9");
        assert_eq!(server.seen("/events").len(), 1, "the follow asked again");
    }
}

fn printed(id: &str) -> String {
    format!("{id:0>32}")
}

fn checked_cursor(cursor: &str, checked: Option<bool>) -> String {
    let mut frame = stream_cursor(cursor);
    if let Some(checked) = checked {
        frame = frame.replace(
            "\"cursor_fingerprint\":null,",
            &format!(
                "\"cursor_fingerprint\":\"{}\",\"resume_checked\":{checked},",
                printed(cursor)
            ),
        );
    }
    frame
}

fn eleven_printed() -> String {
    let mut payload: serde_json::Value =
        serde_json::from_str(&item_payload("item.created", "n1", NOTE, 11)).unwrap();
    payload["event_fingerprint"] = printed("11").into();
    event("11", "item.created", &payload.to_string())
}

#[test]
fn a_resume_names_the_cursors_fingerprint_and_keeps_it_beside_the_cursor_it_takes() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on(
        "/events",
        vec![stream(
            vec![
                checked_cursor("10", Some(true)),
                eleven_printed(),
                stream_live(Some("11")),
            ],
            Then::End,
        )],
    );
    let (_dir, core) = hydrated(&server);
    {
        let conn = core.conn().unwrap();
        store::set_cursor(&conn, "10", Some(&printed("10"))).unwrap();
    }
    core.catch_up().unwrap();
    let seen = server.seen("/events");
    assert_eq!(seen[0].last_event_id.as_deref(), Some("10"));
    assert_eq!(seen[0].cursor_fingerprint, Some(printed("10")));
    assert_eq!(stored_cursor(&core).as_deref(), Some("11"));
    assert_eq!(
        store::cursor_fingerprint(&core.conn().unwrap()).unwrap(),
        Some(printed("11"))
    );
}

#[test]
fn a_copy_with_no_fingerprint_names_none_and_holds_one_after_the_resume() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on(
        "/events",
        vec![stream(
            vec![
                stream_cursor("10"),
                eleven_printed(),
                stream_live(Some("11")),
            ],
            Then::End,
        )],
    );
    let (_dir, core) = hydrated(&server);
    core.catch_up().unwrap();
    assert_eq!(
        server.seen("/events")[0].cursor_fingerprint.as_deref(),
        Some("none")
    );
    assert_eq!(
        store::cursor_fingerprint(&core.conn().unwrap()).unwrap(),
        Some(printed("11"))
    );
}

#[test]
fn a_resume_the_server_does_not_say_it_compared_ends_loudly_and_keeps_the_copy() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on(
        "/events",
        vec![stream(
            vec![
                checked_cursor("10", None),
                eleven_printed(),
                stream_live(Some("11")),
            ],
            Then::End,
        )],
    );
    let (_dir, core) = hydrated(&server);
    {
        let conn = core.conn().unwrap();
        store::set_cursor(&conn, "10", Some(&printed("10"))).unwrap();
    }
    match core.catch_up() {
        Err(CoreError::StreamIncomplete { reason, .. }) => assert_eq!(reason, "resume_unchecked"),
        other => panic!("a resume with no echo ended {other:?}"),
    }
    assert_eq!(stored_cursor(&core).as_deref(), Some("10"));
    assert!(!reach::expired(&core.conn().unwrap()).unwrap());

    // `resume_checked: false`, a cursor the server no longer holds, is an answer.
    server.on(
        "/events",
        vec![stream(
            vec![
                checked_cursor("10", Some(false)),
                eleven_printed(),
                stream_live(Some("11")),
            ],
            Then::End,
        )],
    );
    match core.catch_up() {
        Err(CoreError::CopyExpired { reason, .. }) => assert_eq!(
            divergence(&reason),
            Some(crate::model::HydrateRestart::HeadAgedOut),
            "{reason}"
        ),
        other => panic!("a resume the server could not compare ended {other:?}"),
    }
}

#[test]
fn a_log_that_went_back_expires_the_copy_as_a_restored_server() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on(
        "/events",
        vec![crate::scripted::refusal(409, "log_went_back")],
    );
    let (_dir, core) = hydrated(&server);
    {
        let conn = core.conn().unwrap();
        store::set_cursor(&conn, "10", Some(&printed("10"))).unwrap();
    }
    match core.catch_up() {
        Err(CoreError::CopyExpired { reason, .. }) => assert_eq!(
            divergence(&reason),
            Some(crate::model::HydrateRestart::HeadPastLog),
            "{reason}"
        ),
        other => panic!("a log that went back ended {other:?}"),
    }
    assert!(reach::expired(&core.conn().unwrap()).unwrap());
}

#[test]
fn the_probe_before_a_row_write_expires_the_copy_where_the_log_went_back() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on(
        "/events",
        vec![crate::scripted::refusal(409, "log_went_back")],
    );
    let (_dir, core) = hydrated(&server);
    store::set_cursor(&core.conn().unwrap(), "10", Some(&printed("10"))).unwrap();
    match core.catch_up_before_rows(&AtomicBool::new(false)) {
        Err(CoreError::CopyExpired { reason, .. }) => assert_eq!(
            divergence(&reason),
            Some(crate::model::HydrateRestart::HeadPastLog),
            "{reason}"
        ),
        other => panic!("a log that went back let the row write through: {other:?}"),
    }
    assert!(reach::expired(&core.conn().unwrap()).unwrap());
}

#[test]
fn the_probe_before_a_row_write_expires_a_copy_with_no_fingerprint_where_the_log_ends_behind_it() {
    for frames in [
        vec![stream_cursor("9"), cursor_ahead("10", "9")],
        vec![stream_cursor("9"), stream_live(Some("9"))],
    ] {
        let server = Scripted::start();
        server.on("/types", vec![types(&[(NOTE, None)])]);
        server.on("/events", vec![stream(frames, Then::End)]);
        let (_dir, core) = hydrated(&server);
        expired(
            core.catch_up_before_rows(&AtomicBool::new(false)),
            &core,
            "9",
        );
    }
}

#[test]
fn the_probe_before_a_row_write_refuses_it_where_the_server_does_not_say_it_compared() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on(
        "/events",
        vec![stream(
            vec![checked_cursor("10", None), stream_live(Some("10"))],
            Then::End,
        )],
    );
    let (_dir, core) = hydrated(&server);
    store::set_cursor(&core.conn().unwrap(), "10", Some(&printed("10"))).unwrap();
    assert_eq!(
        core.catch_up_before_rows(&AtomicBool::new(false)),
        Err(resume_unchecked())
    );
    assert!(!reach::expired(&core.conn().unwrap()).unwrap());

    // The witness: a stream that says it compared lets the write go.
    server.on(
        "/events",
        vec![stream(
            vec![checked_cursor("10", Some(true)), stream_live(Some("10"))],
            Then::End,
        )],
    );
    core.catch_up_before_rows(&AtomicBool::new(false)).unwrap();
}
