use super::*;
use crate::test_support::{Quiet, draft, quiet};

/// Answers each renewal from its list in order, and records what it was handed.
struct Renewing {
    answers: std::sync::Mutex<Vec<Result<String, RenewalError>>>,
    refused: std::sync::Mutex<Vec<String>>,
}

impl Renewing {
    fn answering(answers: Vec<Result<String, RenewalError>>) -> Arc<Renewing> {
        Arc::new(Renewing {
            answers: std::sync::Mutex::new(answers),
            refused: std::sync::Mutex::default(),
        })
    }

    fn asked(&self) -> Vec<String> {
        self.refused.lock().unwrap().clone()
    }
}

impl CredentialRenewer for Renewing {
    fn renew(&self, refused: String) -> Result<String, RenewalError> {
        self.refused.lock().unwrap().push(refused);
        self.answers.lock().unwrap().remove(0)
    }
}

fn renewing_copy(server: &Quiet, renewer: &Arc<Renewing>) -> (tempfile::TempDir, Arc<Core>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite").display().to_string();
    let renewer: Arc<dyn CredentialRenewer> = renewer.clone();
    let core = Core::open(
        path,
        Some(server.url.clone()),
        Some("stale".into()),
        Some(renewer),
    )
    .unwrap();
    (dir, core)
}

/// A hydrated copy with two creates queued, whose token the server refuses from now on.
fn expired_with_writes(server: &Quiet, renewer: &Arc<Renewing>) -> (tempfile::TempDir, Arc<Core>) {
    let (dir, core) = renewing_copy(server, renewer);
    core.hydrate(vec!["core.note".into()], SliceTier::Library, None)
        .unwrap();
    for title in ["first", "later"] {
        core.create_item(draft("core.note", &format!(r#"{{"title":"{title}"}}"#)))
            .unwrap();
    }
    server.refuse("stale");
    (dir, core)
}

#[test]
fn a_refused_token_is_renewed_through_the_app_and_the_new_one_sent() {
    let server = quiet();
    server.refuse("stale");
    let renewer = Renewing::answering(vec![Ok("fresh".into())]);
    let (_dir, core) = renewing_copy(&server, &renewer);

    core.server_catalog(None).unwrap();
    let sent: Vec<_> = server
        .sent_since(0)
        .into_iter()
        .map(|(_, path, authorization)| (path, authorization))
        .collect();
    assert_eq!(
        sent[..2],
        [
            ("/types".to_string(), Some("Bearer stale".to_string())),
            ("/types".to_string(), Some("Bearer fresh".to_string())),
        ]
    );
    assert_eq!(renewer.asked(), vec!["stale".to_string()]);

    let from = server.asked();
    core.server_catalog(None).unwrap();
    assert!(
        server
            .sent_since(from)
            .iter()
            .all(|(_, _, authorization)| authorization.as_deref() == Some("Bearer fresh")),
        "a later call did not send the renewed token"
    );
    assert_eq!(renewer.asked().len(), 1, "a token in use was renewed again");
}

#[test]
#[ignore = "needs a running server: MARFA_TEST_URL and MARFA_TEST_KEY"]
fn a_copy_renews_a_token_the_server_refuses_and_drains_under_the_new_one() {
    let url = std::env::var("MARFA_TEST_URL").expect("MARFA_TEST_URL names the server");
    let key = std::env::var("MARFA_TEST_KEY").expect("MARFA_TEST_KEY holds a working key");
    let renewer = Renewing::answering(vec![Ok(key)]);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite").display().to_string();
    let core = Core::open(
        path,
        Some(url),
        Some("marfa_refused_by_the_server".into()),
        Some(renewer.clone() as Arc<dyn CredentialRenewer>),
    )
    .unwrap();
    core.hydrate(vec!["core.note".into()], SliceTier::Library, None)
        .unwrap();
    core.create_item(draft(
        "core.note",
        r#"{"title":"renewed","body":"sent under a renewed token"}"#,
    ))
    .unwrap();
    let report = core.drain(None).unwrap();
    assert_eq!((report.answered, report.undelivered), (1, 0), "{report:?}");
    assert_eq!(
        renewer.asked(),
        vec!["marfa_refused_by_the_server".to_string()]
    );
}

#[test]
fn an_ended_sign_in_stops_the_drain_keeps_the_writes_and_is_not_renewed_again() {
    let server = quiet();
    let renewer = Renewing::answering(vec![
        Err(RenewalError::Ended {
            message: "invalid_grant".into(),
        }),
        Ok("fresh".into()),
    ]);
    let (_dir, core) = expired_with_writes(&server, &renewer);
    let before = format!("{:?}", core.queue().unwrap());

    for _ in 0..2 {
        let from = server.asked();
        let error = core.drain(None).unwrap_err();
        assert!(
            matches!(&error, MarfaError::SignedOut { origin, .. } if *origin == server.url),
            "{error:?}"
        );
        assert_eq!(error.code(), "signed_out");
        assert_eq!(
            server.bearing_since(from).len(),
            1,
            "the drain sent more once the sign-in had ended"
        );
    }
    assert_eq!(format!("{:?}", core.queue().unwrap()), before);
    // The renewer still had a token to answer, and was not asked for it.
    assert_eq!(renewer.asked(), vec!["stale".to_string()]);
}

#[test]
fn a_renewal_the_network_stopped_keeps_the_writes_queued_and_renews_later() {
    let server = quiet();
    let renewer = Renewing::answering(vec![
        Err(RenewalError::Unavailable {
            message: "the token endpoint did not answer".into(),
        }),
        Ok("fresh".into()),
    ]);
    let (_dir, core) = expired_with_writes(&server, &renewer);
    let before = format!("{:?}", core.queue().unwrap());

    let from = server.asked();
    let report = core.drain(None).unwrap();
    assert!(
        report
            .unavailable
            .as_deref()
            .is_some_and(|why| why.contains("the token endpoint did not answer")),
        "{report:?}"
    );
    assert_eq!((report.answered, report.undelivered), (0, 2));
    assert_eq!(server.bearing_since(from).len(), 1);
    assert_eq!(format!("{:?}", core.queue().unwrap()), before);

    core.server_catalog(None).unwrap();
    assert_eq!(
        renewer.asked(),
        vec!["stale".to_string(), "stale".to_string()]
    );
    assert_eq!(
        server.sent_since(from).last().unwrap().2.as_deref(),
        Some("Bearer fresh")
    );
}

#[test]
fn a_refused_renewal_reaches_the_app_as_its_own_error_keeps_the_writes_and_is_asked_again() {
    let server = quiet();
    let renewer = Renewing::answering(vec![
        Err(RenewalError::Refused {
            reason: RenewalFailure::Unreadable,
            message: "the answer was not a token".into(),
        }),
        Err(RenewalError::Refused {
            reason: RenewalFailure::Redirected,
            message: "the token endpoint redirected".into(),
        }),
        Ok("fresh".into()),
    ]);
    let (_dir, core) = expired_with_writes(&server, &renewer);
    let before = format!("{:?}", core.queue().unwrap());

    for reason in [RenewalFailure::Unreadable, RenewalFailure::Redirected] {
        let error = core.drain(None).unwrap_err();
        assert!(
            matches!(&error, MarfaError::RenewalRefused { reason: said, message }
                if *said == reason && !message.is_empty()),
            "{error:?}"
        );
        assert_eq!(error.code(), "renewal_refused");
        assert_eq!(format!("{:?}", core.queue().unwrap()), before);
    }
    assert_eq!(
        renewer.asked().len(),
        2,
        "a refused renewal was not asked again"
    );

    // The witness: the renewer's next answer is a token, and the drain then sends.
    let report = core.drain(None).unwrap();
    assert_eq!(report.undelivered, 0, "{report:?}");
    assert_eq!(renewer.asked().len(), 3);
}
