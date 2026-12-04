use crate::errors::describe;

#[test]
fn refusal_messages_keep_one_classification_and_distinct_detail_codes() {
    use marfa_core::CoreError as E;
    assert_eq!(
        describe(&E::Unauthorized {
            server: None,
            code: "unauthorized".into(),
            message: "Authentication required".into()
        })
        .0,
        "unauthorized: Authentication required"
    );
    assert_eq!(
        describe(&E::UnknownType {
            server: None,
            message: "Unknown type: acme.absent".into()
        })
        .0,
        "unknown_type: acme.absent"
    );
    assert_eq!(
        describe(&E::Validation {
            server: None,
            code: "invalid_properties".into(),
            message: "read: Expected boolean".into(),
            details: None,
        })
        .0,
        "validation: (invalid_properties) read: Expected boolean"
    );
}

#[test]
fn an_error_carries_the_fields_the_swift_binding_carries() {
    use marfa_core::CoreError as E;
    use serde_json::json;
    let fields = |error: E| describe(&error).1;
    assert_eq!(
        fields(E::RateLimited {
            code: "rate_limited".into(),
            message: String::new(),
            retry_after_seconds: Some(7),
            details: Some(Box::new(json!({ "scope": "key" }))),
            request_id: None,
        }),
        vec![
            ("retryAfterSeconds", json!(7)),
            (
                "server",
                json!({ "status": 429, "code": "rate_limited", "details": { "scope": "key" }, "requestId": null })
            ),
        ]
    );
    assert_eq!(
        fields(E::WrongSchema {
            path: "/store".into(),
            reason: "its table queue".into(),
            unsent: Some(2),
            folder: None,
            release: None,
        }),
        vec![
            ("path", json!("/store")),
            ("reason", json!("its table queue")),
            ("unsent", json!(2)),
        ]
    );
    assert_eq!(
        fields(E::ContractMismatch {
            origin: "https://marfa.example".into(),
            served: Some("4".into()),
            expected: 3,
            status: Some(201),
            write_sent: true,
            refusal: marfa_core::ContractRefusal::Unread,
        }),
        vec![
            ("origin", json!("https://marfa.example")),
            ("served", json!("4")),
            ("expected", json!(3)),
            ("writeSent", json!(true)),
            (
                "server",
                json!({ "status": 201, "code": null, "details": null, "requestId": null })
            ),
        ]
    );
    assert_eq!(
        fields(E::ServerTooOld {
            served: "0.0.74".into(),
            oldest: "0.0.78".into(),
        }),
        vec![("served", json!("0.0.74")), ("oldest", json!("0.0.78"))]
    );
    assert_eq!(
        fields(E::Validation {
            server: None,
            code: "edge_constraint_violation".into(),
            message: String::new(),
            details: Some(Box::new(json!({ "constraint": "duplicate" }))),
        }),
        vec![(
            "local",
            json!({ "code": "edge_constraint_violation", "details": { "constraint": "duplicate" } })
        )]
    );
    let answered = fields(E::NotFound {
        server: Some(Box::new(marfa_core::ServerAnswer {
            status: 404,
            code: Some("item_not_found".into()),
            details: Some(json!({ "trashed": true })),
            request_id: None,
        })),
        code: "item_not_found".into(),
        message: String::new(),
    });
    assert_eq!(
        answered,
        vec![(
            "server",
            json!({ "status": 404, "code": "item_not_found", "details": { "trashed": true }, "requestId": null })
        )]
    );
    let reworded = fields(E::Unauthorized {
        server: Some(Box::new(marfa_core::ServerAnswer {
            status: 401,
            code: Some("unauthorized".into()),
            details: None,
            request_id: None,
        })),
        code: "credential_refused".into(),
        message: String::new(),
    });
    assert_eq!(reworded.len(), 2, "{reworded:?}");
    assert_eq!(
        reworded[1],
        (
            "local",
            json!({ "code": "credential_refused", "details": null })
        )
    );
    // A failed renewal carries its cause's fields, as it carries its code.
    let cause = E::BytesAbsent {
        hash: "sha256:a".into(),
        reason: "none".into(),
    };
    assert_eq!(
        fields(E::RenewalFailed(Box::new(cause.clone()))),
        fields(cause)
    );
    assert!(fields(E::NoServer).is_empty());
}

#[test]
fn local_failures_cross_with_their_own_codes_through_renewal() {
    use marfa_core::CoreError as E;
    for (cause, code) in [
        (E::StorageFull("full".into()), "storage_full"),
        (E::StoreBusy("database is locked".into()), "store_busy"),
        (
            E::SignedOut {
                origin: "https://marfa.example".into(),
            },
            "signed_out",
        ),
        (E::NoKeychain("locked".into()), "no_keychain"),
        (E::Io("unavailable".into()), "io"),
        (
            E::Redirected {
                origin: "https://marfa.example".into(),
                status: 302,
                location: None,
            },
            "redirect",
        ),
    ] {
        assert!(
            describe(&E::RenewalFailed(Box::new(cause)))
                .0
                .starts_with(&format!("{code}: "))
        );
    }
}

#[test]
fn a_contract_refusal_crosses_under_its_own_code() {
    let error = describe(&marfa_core::CoreError::ContractMismatch {
        origin: "https://marfa.example".into(),
        served: Some("4".into()),
        expected: 3,
        status: Some(200),
        write_sent: false,
        refusal: marfa_core::ContractRefusal::Unread,
    });
    assert!(error.0.starts_with("contract_mismatch: "), "{}", error.0);
}
