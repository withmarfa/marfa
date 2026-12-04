use super::*;

#[test]
fn every_error_crosses_with_the_code_the_core_names_it_by() {
    use marfa_core::CoreError as E;
    let text = || "text".to_string();
    let all = vec![
        E::NotFound {
            server: None,
            code: text(),
            message: text(),
        },
        E::Unauthorized {
            server: None,
            code: text(),
            message: text(),
        },
        E::Forbidden {
            server: None,
            code: text(),
            message: text(),
        },
        E::Validation {
            server: None,
            code: text(),
            message: text(),
            details: None,
        },
        E::UnknownType {
            message: text(),
            server: None,
        },
        E::RateLimited {
            code: text(),
            message: text(),
            retry_after_seconds: None,
            details: None,
            request_id: None,
        },
        E::Server {
            status: 500,
            code: text(),
            message: text(),
            details: None,
            request_id: None,
        },
        E::Io(text()),
        E::Network(text()),
        E::Unnamed {
            origin: text(),
            status: 502,
            retry_after_seconds: None,
        },
        E::Decoding(text()),
        E::SignedOut { origin: text() },
        E::NoKeychain(text()),
        E::StorageFull(text()),
        E::Store(text()),
        E::StoreBusy(text()),
        E::Redirected {
            origin: text(),
            status: 302,
            location: None,
        },
        E::NoServer,
        E::NoCursor,
        E::HydrationIncomplete,
        E::NoCatalog,
        E::ReadingHandle,
        E::FirstSyncWaiting,
        E::SyncPaused,
        E::WrongSchema {
            path: text(),
            reason: text(),
            unsent: None,
            folder: None,
            release: None,
        },
        E::StoreDamaged {
            path: text(),
            reason: text(),
            unsent: None,
            set_aside_stopped: false,
        },
        E::UnsentDiffers {
            path: text(),
            unsent: None,
        },
        E::CopyExpired {
            reason: text(),
            server: None,
        },
        E::StreamIncomplete {
            reason: text(),
            server: None,
        },
        E::WrongServer {
            expected: text(),
            got: text(),
        },
        E::BytesAbsent {
            hash: text(),
            reason: text(),
        },
        E::NoRoom {
            hash: text(),
            size: 5,
            free: 3,
        },
        E::ContractMismatch {
            origin: text(),
            served: None,
            expected: 1,
            status: None,
            write_sent: false,
            refusal: marfa_core::ContractRefusal::Unread,
        },
        E::ServerTooOld {
            served: "0.0.74".into(),
            oldest: "0.0.78".into(),
        },
        E::RenewalRefused {
            reason: marfa_core::RenewalFailure::Refused,
            message: text(),
        },
        E::Invalid(text()),
        E::NotAnswerable(text()),
        E::Fault(text()),
        E::Canceled,
    ];
    for error in &all {
        assert_eq!(MarfaError::from(error.clone()).code(), error.code());
    }
    let mut named: Vec<&str> = all.iter().map(E::code).collect();
    named.sort_unstable();
    let mut listed: Vec<&str> = marfa_core::ERROR_CODES.to_vec();
    listed.sort_unstable();
    assert_eq!(named, listed, "a code of the core's has no case here");
    let wrapped = E::RenewalFailed(Box::new(E::Forbidden {
        server: None,
        code: text(),
        message: text(),
    }));
    assert_eq!(MarfaError::from(wrapped.clone()).code(), wrapped.code());
}

#[test]
fn a_failed_catch_up_crosses_with_whether_it_changed_the_catalog() {
    for catalog_changed in [false, true] {
        let crossed = CatchUpError::from(marfa_core::CatchUpFailed {
            error: marfa_core::CoreError::Canceled,
            catalog_changed,
        });
        let CatchUpError::Failed {
            error,
            catalog_changed: told,
        } = &crossed;
        assert_eq!(
            (error.code().as_str(), *told),
            ("canceled", catalog_changed)
        );
        assert_eq!(crossed.to_string(), error.to_string());
    }
}

#[test]
fn every_core_error_crosses_as_its_own_case() {
    use marfa_core::CoreError as E;
    let text = || "x".to_string();
    let crossed: Vec<(MarfaError, &str)> = vec![
        (
            E::NotFound {
                server: None,
                code: text(),
                message: text(),
            }
            .into(),
            "NotFound",
        ),
        (
            E::Unauthorized {
                server: None,
                code: text(),
                message: text(),
            }
            .into(),
            "Unauthorized",
        ),
        (
            E::Forbidden {
                server: None,
                code: text(),
                message: text(),
            }
            .into(),
            "Forbidden",
        ),
        (
            E::Validation {
                server: None,
                code: text(),
                message: text(),
                details: None,
            }
            .into(),
            "Validation",
        ),
        (
            E::UnknownType {
                message: text(),
                server: None,
            }
            .into(),
            "UnknownType",
        ),
        (
            E::RateLimited {
                code: text(),
                message: text(),
                retry_after_seconds: Some(1),
                details: None,
                request_id: None,
            }
            .into(),
            "RateLimited",
        ),
        (
            E::Server {
                status: 500,
                code: text(),
                message: text(),
                details: None,
                request_id: None,
            }
            .into(),
            "Server",
        ),
        (E::Network(text()).into(), "Network"),
        (E::Io(text()).into(), "Io"),
        (
            E::RenewalFailed(Box::new(E::NoKeychain(text()))).into(),
            "NoKeychain",
        ),
        (
            E::Redirected {
                origin: text(),
                status: 302,
                location: None,
            }
            .into(),
            "Redirected",
        ),
        (E::Decoding(text()).into(), "Decoding"),
        (E::Store(text()).into(), "Store"),
        (E::StoreBusy(text()).into(), "StoreBusy"),
        (E::StorageFull(text()).into(), "StorageFull"),
        (E::SignedOut { origin: text() }.into(), "SignedOut"),
        (E::NoKeychain(text()).into(), "NoKeychain"),
        (E::NoServer.into(), "NoServer"),
        (E::NoCursor.into(), "NoCursor"),
        (E::HydrationIncomplete.into(), "HydrationIncomplete"),
        (E::NoCatalog.into(), "NoCatalog"),
        (E::ReadingHandle.into(), "ReadingHandle"),
        (
            E::WrongSchema {
                path: text(),
                reason: text(),
                unsent: Some(1),
                folder: None,
                release: None,
            }
            .into(),
            "WrongSchema",
        ),
        (
            E::StoreDamaged {
                path: text(),
                reason: text(),
                unsent: Some(1),
                set_aside_stopped: true,
            }
            .into(),
            "StoreDamaged",
        ),
        (
            E::UnsentDiffers {
                path: text(),
                unsent: Some(2),
            }
            .into(),
            "UnsentDiffers",
        ),
        (
            E::CopyExpired {
                reason: text(),
                server: None,
            }
            .into(),
            "CopyExpired",
        ),
        (
            E::StreamIncomplete {
                reason: text(),
                server: None,
            }
            .into(),
            "StreamIncomplete",
        ),
        (
            E::WrongServer {
                expected: text(),
                got: text(),
            }
            .into(),
            "WrongServer",
        ),
        (
            E::BytesAbsent {
                hash: "sha256:h".into(),
                reason: text(),
            }
            .into(),
            "BytesAbsent",
        ),
        (
            E::NoRoom {
                hash: "sha256:h".into(),
                size: 5,
                free: 4,
            }
            .into(),
            "NoRoom",
        ),
        (
            E::ContractMismatch {
                origin: text(),
                served: Some("4".into()),
                expected: 3,
                status: Some(200),
                write_sent: false,
                refusal: marfa_core::ContractRefusal::Unread,
            }
            .into(),
            "ContractMismatch",
        ),
        (
            E::ServerTooOld {
                served: "0.0.74".into(),
                oldest: "0.0.78".into(),
            }
            .into(),
            "ServerTooOld",
        ),
        (
            E::RenewalRefused {
                reason: marfa_core::RenewalFailure::Redirected,
                message: text(),
            }
            .into(),
            "RenewalRefused",
        ),
        (E::Invalid(text()).into(), "Invalid"),
        (E::Fault(text()).into(), "Fault"),
        (
            E::Unnamed {
                origin: text(),
                status: 401,
                retry_after_seconds: None,
            }
            .into(),
            "Unnamed",
        ),
    ];
    for (error, name) in &crossed {
        let debug = format!("{error:?}");
        assert!(
            debug.starts_with(&format!("{name} ")) || debug.starts_with(&format!("{name} {{")),
            "{name} crossed as {debug}"
        );
    }
    assert!(matches!(
        &crossed.iter().find(|(_, name)| *name == "BytesAbsent").unwrap().0,
        MarfaError::BytesAbsent { hash, .. } if hash == "sha256:h"
    ));
    assert!(matches!(
        &crossed.iter().find(|(_, name)| *name == "ContractMismatch").unwrap().0,
        MarfaError::ContractMismatch { served: Some(served), expected: 3, .. } if served == "4"
    ));
    assert!(matches!(
        &crossed.iter().find(|(_, name)| *name == "ServerTooOld").unwrap().0,
        MarfaError::ServerTooOld { served, oldest, message }
            if served == "0.0.74" && oldest == "0.0.78"
                && message.contains("0.0.74") && message.contains("0.0.78")
    ));
    assert!(matches!(
        &crossed
            .iter()
            .find(|(_, name)| *name == "Unnamed")
            .unwrap()
            .0,
        MarfaError::Unnamed { status: 401, .. }
    ));
}

#[test]
fn a_server_answer_crosses_beside_the_devices_own_code_and_only_where_one_answered() {
    use marfa_core::CoreError as E;
    let details = serde_json::json!({ "grant": { "name": "core.note" } });
    let answered = |status, code: &str| {
        Some(Box::new(marfa_core::ServerAnswer {
            status,
            code: Some(code.into()),
            details: Some(details.clone()),
            request_id: None,
        }))
    };
    let crossed = MarfaError::from(E::Forbidden {
        code: "type_not_permitted".into(),
        message: "no".into(),
        server: answered(403, "type_not_permitted"),
    });
    let MarfaError::Forbidden { code, server, .. } = crossed else {
        panic!("a Forbidden crossed as another case");
    };
    let server = server.expect("the answer crossed");
    assert_eq!(code, "type_not_permitted");
    assert_eq!(
        (server.status, server.code.as_deref()),
        (403, Some("type_not_permitted"))
    );
    assert_eq!(server.details, Some(JsonValue::from(details.clone())));

    let expired = MarfaError::from(E::CopyExpired {
        reason: "credential_ended".into(),
        server: answered(401, "unauthorized"),
    });
    assert!(matches!(
        expired,
        MarfaError::CopyExpired {
            server: Some(ServerAnswer { status: 401, .. }),
            ..
        }
    ));

    let local = MarfaError::from(E::not_held("x"));
    assert!(matches!(local, MarfaError::NotFound { server: None, .. }));

    let carried = MarfaError::from(E::Server {
        status: 500,
        code: "internal_error".into(),
        message: "no".into(),
        details: Some(Box::new(details.clone())),
        request_id: None,
    });
    assert!(matches!(
        carried,
        MarfaError::Server {
            details: Some(_),
            ..
        }
    ));
}

/// What a Swift error says a server sent, as an app reads it.
fn said_by_server(error: &MarfaError) -> Option<ServerAnswer> {
    match error {
        MarfaError::NotFound { server, .. }
        | MarfaError::Unauthorized { server, .. }
        | MarfaError::Forbidden { server, .. }
        | MarfaError::Validation { server, .. }
        | MarfaError::UnknownType { server, .. }
        | MarfaError::RateLimited { server, .. }
        | MarfaError::Server { server, .. }
        | MarfaError::Unnamed { server, .. }
        | MarfaError::Redirected { server, .. }
        | MarfaError::ContractMismatch { server, .. }
        | MarfaError::CopyExpired { server, .. }
        | MarfaError::StreamIncomplete { server, .. } => server.clone(),
        _ => None,
    }
}

#[test]
fn every_error_a_server_answer_reached_crosses_with_that_answer() {
    use marfa_core::CoreError as E;
    let details = || Box::new(serde_json::json!({ "current_version": 4 }));
    let server = || E::Server {
        status: 409,
        code: "version_conflict".into(),
        message: "stale".into(),
        details: Some(details()),
        request_id: None,
    };
    let answered = [
        server(),
        E::RenewalFailed(Box::new(server())),
        E::RateLimited {
            code: "rate_limited".into(),
            message: "slow".into(),
            retry_after_seconds: Some(3),
            details: Some(details()),
            request_id: None,
        },
        E::Unnamed {
            origin: "https://marfa.example".into(),
            status: 502,
            retry_after_seconds: None,
        },
        E::Redirected {
            origin: "https://marfa.example".into(),
            status: 308,
            location: Some("https://elsewhere.example".into()),
        },
        E::ContractMismatch {
            origin: "https://marfa.example".into(),
            served: Some("4".into()),
            expected: 3,
            status: Some(409),
            write_sent: true,
            refusal: marfa_core::ContractRefusal::Unread,
        },
    ];
    for error in answered {
        let said = error.answer().expect("the core says a server answered");
        let crossed = MarfaError::from(error);
        assert_eq!(
            said_by_server(&crossed),
            Some(ServerAnswer::from(said)),
            "{crossed:?}"
        );
    }
    let conflict = said_by_server(&MarfaError::from(server())).unwrap();
    assert_eq!(
        (conflict.status, conflict.code.as_deref()),
        (409, Some("version_conflict"))
    );
    assert_eq!(
        conflict.details,
        Some(JsonValue::from(serde_json::json!({ "current_version": 4 })))
    );

    // The witnesses: no answer was read where the core read none.
    for unanswered in [
        E::Network("down".into()),
        E::ContractMismatch {
            origin: "https://marfa.example".into(),
            served: None,
            expected: 3,
            status: None,
            write_sent: false,
            refusal: marfa_core::ContractRefusal::Unread,
        },
        E::Decoding("not JSON".into()),
    ] {
        assert_eq!(unanswered.answer(), None);
        assert_eq!(said_by_server(&MarfaError::from(unanswered)), None);
    }
}

#[test]
fn a_damaged_store_crosses_with_whether_its_set_aside_stopped() {
    for stopped in [false, true] {
        let crossed: MarfaError = marfa_core::CoreError::StoreDamaged {
            path: "core.sqlite".into(),
            reason: "a reason".into(),
            unsent: Some(2),
            set_aside_stopped: stopped,
        }
        .into();
        assert!(
            matches!(
                crossed,
                MarfaError::StoreDamaged { unsent: Some(2), set_aside_stopped, .. }
                    if set_aside_stopped == stopped
            ),
            "{crossed:?}"
        );
    }
}

#[test]
fn a_contract_refusal_crosses_with_its_status_and_whether_a_write_went() {
    for (status, write_sent) in [(Some(201), true), (Some(200), false), (None, false)] {
        let crossed: MarfaError = marfa_core::CoreError::ContractMismatch {
            origin: "https://marfa.example".into(),
            served: None,
            expected: 3,
            status,
            write_sent,
            refusal: marfa_core::ContractRefusal::Unread,
        }
        .into();
        assert!(
            matches!(
                crossed,
                MarfaError::ContractMismatch {
                    served: None,
                    expected: 3,
                    status: crossed_status,
                    write_sent: crossed_write,
                    ..
                } if crossed_status == status && crossed_write == write_sent
            ),
            "{crossed:?}"
        );
    }
}
