use serde_json::Value;

use super::test_support::{bulk, hydrate, pinned_copy};
use crate::scripted::{self, Answer, Scripted};
use crate::{Core, CoreError, store};

fn hydrated_copy(server: &Scripted) -> std::sync::Arc<Core> {
    let (core, _) = pinned_copy(server, 0);
    hydrate(&core).unwrap();
    server.on("/items", Vec::new());
    core
}

fn ids(range: std::ops::Range<usize>) -> Vec<String> {
    range.map(|at| format!("end-{at:03}")).collect()
}

fn bulk_of(ids: &[String]) -> Answer {
    let rows: Vec<(&str, bool)> = ids.iter().map(|id| (id.as_str(), true)).collect();
    bulk(&rows)
}

#[test]
fn pinning_many_rows_reads_a_hundred_to_a_request() {
    let server = Scripted::start();
    let core = hydrated_copy(&server);
    let wanted = ids(0..250);
    server.on(
        "/items/bulk-get",
        wanted.chunks(100).map(bulk_of).collect::<Vec<_>>(),
    );

    let answered = core.pin_many(&wanted);

    let sizes: Vec<usize> = server
        .seen("/items/bulk-get")
        .iter()
        .map(|seen| {
            serde_json::from_slice::<Value>(&seen.body).unwrap()["ids"]
                .as_array()
                .unwrap()
                .len()
        })
        .collect();
    assert_eq!(sizes, [100, 100, 50]);
    assert_eq!(answered.len(), 250);
    assert!(answered.iter().all(|(_, held)| matches!(held, Ok(true))));
    let conn = core.conn().unwrap();
    assert_eq!(store::pins(&conn).unwrap(), wanted);
    assert!(wanted.iter().all(|id| store::item_held(&conn, id).unwrap()));
}

#[test]
fn pinning_a_page_with_rows_that_are_gone_or_refused_pins_only_the_rest() {
    let server = Scripted::start();
    let core = hydrated_copy(&server);
    server.on("/items/bulk-get", vec![bulk(&[("fresh", true)])]);

    let wanted: Vec<String> = ["gone", "refused", "fresh"].map(String::from).into();
    let answered: Vec<(String, bool)> = core
        .pin_many(&wanted)
        .into_iter()
        .map(|(id, held)| (id, held.unwrap()))
        .collect();

    assert_eq!(
        answered,
        [
            ("gone".to_string(), false),
            ("refused".to_string(), false),
            ("fresh".to_string(), true),
        ]
    );
    let conn = core.conn().unwrap();
    assert_eq!(store::pins(&conn).unwrap(), ["fresh"]);
    assert!(!store::item_held(&conn, "gone").unwrap());
    assert!(!store::item_held(&conn, "refused").unwrap());
    assert!(!store::pinned(&conn, "gone").unwrap());
}

#[test]
fn a_page_that_ends_the_pass_leaves_the_later_pages_unread() {
    let server = Scripted::start();
    let core = hydrated_copy(&server);
    let wanted = ids(0..250);
    server.on(
        "/items/bulk-get",
        vec![
            bulk_of(&wanted[..100]),
            scripted::refusal(429, "rate_limited"),
            bulk_of(&wanted[200..]),
        ],
    );

    let answered = core.pin_many(&wanted);

    assert_eq!(
        server.seen("/items/bulk-get").len(),
        2,
        "a page was read after it"
    );
    assert_eq!(answered.len(), 250);
    assert!(
        answered[..100]
            .iter()
            .all(|(_, held)| matches!(held, Ok(true)))
    );
    assert!(answered[100..].iter().all(|(_, held)| held.is_err()));
    let conn = core.conn().unwrap();
    assert_eq!(store::pins(&conn).unwrap(), wanted[..100].to_vec());
}

#[test]
fn a_page_the_server_fails_with_a_5xx_fails_only_its_own_rows() {
    let server = Scripted::start();
    let core = hydrated_copy(&server);
    let wanted = ids(0..250);
    server.on(
        "/items/bulk-get",
        vec![
            bulk_of(&wanted[..100]),
            scripted::refusal(503, "unavailable"),
            bulk_of(&wanted[200..]),
        ],
    );

    let answered = core.pin_many(&wanted);

    assert_eq!(server.seen("/items/bulk-get").len(), 3);
    assert!(
        answered[..100]
            .iter()
            .all(|(_, held)| matches!(held, Ok(true)))
    );
    assert!(answered[100..200].iter().all(|(_, held)| held.is_err()));
    assert!(
        answered[200..]
            .iter()
            .all(|(_, held)| matches!(held, Ok(true)))
    );
}

#[test]
fn only_a_failure_that_reaches_every_page_ends_the_pass() {
    let ends = |error: CoreError| crate::pin_pass_ends(&error);
    assert!(ends(CoreError::Canceled));
    assert!(ends(CoreError::NoServer));
    assert!(ends(CoreError::Network("offline".into())));
    assert!(ends(CoreError::RateLimited {
        code: "rate_limited".into(),
        message: String::new(),
        retry_after_seconds: None,
        details: None,
        request_id: None,
    }));
    assert!(!ends(CoreError::Server {
        status: 503,
        code: "unavailable".into(),
        message: String::new(),
        details: None,
        request_id: None,
    }));
    assert!(!ends(CoreError::Invalid("bad".into())));
}

#[test]
fn a_pin_page_whose_pins_cannot_all_be_taken_leaves_none() {
    let server = Scripted::start();
    let core = hydrated_copy(&server);
    {
        let conn = core.conn().unwrap();
        conn.execute_batch(
            "CREATE TRIGGER refuse_third BEFORE INSERT ON pins WHEN NEW.item_id = 'end-002'
                 BEGIN SELECT RAISE(ABORT, 'refused'); END",
        )
        .unwrap();
    }
    let wanted = ids(0..3);

    let answered = core.pin_many(&wanted);

    assert!(answered.iter().all(|(_, held)| held.is_err()));
    assert!(store::pins(&core.conn().unwrap()).unwrap().is_empty());
}

#[test]
fn a_failed_unpin_leaves_no_later_pin_and_the_reads_own_error_wins() {
    let server = Scripted::start();
    let core = hydrated_copy(&server);
    {
        let conn = core.conn().unwrap();
        conn.execute_batch(
            "CREATE TRIGGER keep_first BEFORE DELETE ON pins WHEN OLD.item_id = 'end-000'
                 BEGIN SELECT RAISE(ABORT, 'refused'); END",
        )
        .unwrap();
    }
    server.on(
        "/items/bulk-get",
        vec![scripted::refusal(400, "invalid_request")],
    );
    let wanted = ids(0..3);

    let answered = core.pin_many(&wanted);

    assert!(
        answered
            .iter()
            .all(|(_, held)| matches!(held, Err(CoreError::Validation { .. })))
    );
    assert_eq!(store::pins(&core.conn().unwrap()).unwrap(), ["end-000"]);
}

#[test]
fn a_page_that_fails_leaves_its_rows_unpinned_and_the_others_pinned() {
    let server = Scripted::start();
    let core = hydrated_copy(&server);
    let wanted = ids(0..250);
    server.on(
        "/items/bulk-get",
        vec![
            bulk_of(&wanted[..100]),
            scripted::refusal(400, "invalid_request"),
            bulk_of(&wanted[200..]),
        ],
    );

    let answered = core.pin_many(&wanted);

    let failed: Vec<&str> = answered
        .iter()
        .filter(|(_, held)| held.is_err())
        .map(|(id, _)| id.as_str())
        .collect();
    assert_eq!(
        failed,
        wanted[100..200]
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
    );
    assert_eq!(server.seen("/items/bulk-get").len(), 3);
    let conn = core.conn().unwrap();
    let mut held: Vec<String> = wanted[..100].to_vec();
    held.extend_from_slice(&wanted[200..]);
    assert_eq!(store::pins(&conn).unwrap(), held);
    assert!(
        wanted[100..200]
            .iter()
            .all(|id| !store::item_held(&conn, id).unwrap())
    );
}
