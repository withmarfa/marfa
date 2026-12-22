use super::*;
use crate::queue::crossed;
use crate::test_support::parsed;

#[test]
fn every_blocked_reason_crosses_as_itself_both_ways() {
    for reason in marfa_core::BlockedReason::ALL {
        let crossed: BlockedReason = reason.into();
        assert_eq!(marfa_core::BlockedReason::from(crossed), reason);
    }
}

#[test]
fn every_outcome_crosses_with_what_it_carries() {
    use marfa_core::Outcome as O;
    let fields = vec!["title".to_string()];
    assert_eq!(crossed(None), (None, false));
    assert_eq!(crossed(Some(O::Accepted)), (Some(Verdict::Accepted), false));
    assert_eq!(
        crossed(Some(O::Merged {
            fields: fields.clone()
        })),
        (
            Some(Verdict::Merged {
                fields: fields.clone()
            }),
            false
        )
    );
    assert_eq!(
        crossed(Some(O::Conflicted {
            sibling_id: Some("s".into()),
            fields: fields.clone(),
            conflicts: Vec::new(),
        })),
        (
            Some(Verdict::Conflicted {
                sibling_id: Some("s".into()),
                fields,
                conflicts: Vec::new(),
            }),
            false
        )
    );
    let refusal = marfa_core::Refusal::read(
        "type_not_permitted",
        Some(
            r#"{"error":{"code":"type_not_permitted","message":"no","details":{"trashed":true,"errors":[{"path":"/properties/title","message":"long"}],"grant":{"kind":"extension","name":"acme","level":"read"}}}}"#,
        ),
    );
    assert_eq!(
        crossed(Some(O::Refused(refusal))),
        (
            Some(Verdict::Refused {
                refusal: Refusal {
                    reason: "type_not_permitted".into(),
                    code: Some("type_not_permitted".into()),
                    message: Some("no".into()),
                    fields: vec![FieldRefusal {
                        field: "/properties/title".into(),
                        message: "long".into()
                    }],
                    trashed: true,
                    grant: Some(MissingGrant {
                        kind: GrantKind::Extension,
                        name: "acme".into(),
                        level: GrantLevel::Read,
                    }),
                    request_limit: None,
                }
            }),
            false
        )
    );
    let sized = marfa_core::Refusal::read(
        "This write is 5 bytes as a request.",
        Some(
            r#"{"error":{"code":"over_request_limit","message":"This write is 5 bytes as a request."},"request_limit":{"size":5,"limit":4}}"#,
        ),
    );
    assert_eq!(
        crossed(Some(O::Refused(sized))),
        (
            Some(Verdict::Refused {
                refusal: Refusal {
                    reason: "This write is 5 bytes as a request.".into(),
                    code: Some("over_request_limit".into()),
                    message: Some("This write is 5 bytes as a request.".into()),
                    fields: Vec::new(),
                    trashed: false,
                    grant: None,
                    request_limit: Some(RequestLimit { size: 5, limit: 4 }),
                }
            }),
            false
        )
    );
    assert_eq!(
        crossed(Some(O::Conflicted {
            sibling_id: None,
            fields: Vec::new(),
            conflicts: vec![marfa_core::RowConflict {
                row: "r".into(),
                column: "c".into()
            }]
        })),
        (
            Some(Verdict::Conflicted {
                sibling_id: None,
                fields: Vec::new(),
                conflicts: vec![RowConflict {
                    row: "r".into(),
                    column: "c".into()
                }]
            }),
            false
        )
    );
    for reason in marfa_core::BlockedReason::ALL {
        assert_eq!(
            crossed(Some(O::Blocked {
                reason,
                refusal: None
            })),
            (
                Some(Verdict::Blocked {
                    reason: reason.into(),
                    refusal: None,
                }),
                false
            )
        );
    }
    assert_eq!(
        crossed(Some(O::Waiting)),
        (None, true),
        "a write held behind another crossed as a verdict"
    );
    assert_eq!(crossed(Some(O::Dead)), (Some(Verdict::Dead), false));
}

#[test]
fn blocked_grant_crosses_without_losing_the_refusal() {
    let refusal = marfa_core::Refusal::read(
        "credential_refused",
        Some(
            r#"{"error":{"code":"type_not_permitted","message":"No write access","details":{"grant":{"kind":"type","name":"core.note","level":"write"}}}}"#,
        ),
    );
    let outcome = marfa_core::Outcome::of(
        Some(marfa_core::Verdict::Blocked),
        Some("credential_refused"),
        None,
        Vec::new(),
        &[],
        Some(&refusal),
    )
    .unwrap();
    let (
        Some(Verdict::Blocked {
            refusal: Some(refusal),
            ..
        }),
        false,
    ) = crossed(outcome)
    else {
        panic!("the blocked grant lost its parsed refusal");
    };
    assert_eq!(refusal.code.as_deref(), Some("type_not_permitted"));
    assert_eq!(refusal.message.as_deref(), Some("No write access"));
    assert_eq!(
        refusal.grant,
        Some(MissingGrant {
            kind: GrantKind::Type,
            name: "core.note".into(),
            level: GrantLevel::Write
        })
    );
}

/// The scenario is the contract's (`queue-and-verdicts/unclaimed-source-blocks`) and the device fixtures drive it through the core; what is this binding's own is how the report crosses.
#[test]
fn a_drain_report_crosses_with_what_it_answered_and_could_not_deliver() {
    let report = drained(marfa_core::DrainReport {
        answered: 2,
        held: 1,
        undelivered: 3,
        unsent: 4,
        unmade: 5,
        unavailable: Some("the server could not be reached".into()),
        limited: false,
        verdicts: Vec::new(),
        stopped: None,
        refused_by: None,
        unclaimed_sources: vec!["notes".into()],
        retry_after_seconds: Some(7),
    })
    .unwrap();
    assert_eq!(
        (
            report.answered,
            report.held,
            report.undelivered,
            report.unsent,
            report.unmade,
            report.unavailable.as_deref(),
            report.unclaimed_sources,
            report.retry_after_seconds,
        ),
        (
            2,
            1,
            3,
            4,
            5,
            Some("the server could not be reached"),
            vec!["notes".to_string()],
            Some(7)
        )
    );
}

#[test]
fn a_queued_writes_answer_crosses_as_the_value_it_holds() {
    let queued_with = |answer: Option<&str>| {
        let mut write = marfa_core::QueuedWrite {
            id: "q".into(),
            kind: marfa_core::WriteKind::UpdateItem,
            item_id: None,
            to_id: None,
            edge_id: None,
            namespace: None,
            tag: None,
            blob: None,
            base_version: None,
            idempotency_key: "k".into(),
            depends_on: Vec::new(),
            follows: None,
            verdict: None,
            reason: None,
            answer: None,
            refusal: None,
            body: serde_json::json!({ "properties": { "title": "t" } }),
            conflicted_copy_id: None,
            refusals: 0,
            table: None,
            batched_with: None,
            conflicts: Vec::new(),
            environmental_streak: 0,
            last_failure: None,
            seq: 1,
            queued_at: String::new(),
            answered_at: None,
            answered_after_seq: None,
        };
        write.answer = answer.map(str::to_string);
        super::queued(write).unwrap()
    };
    assert_eq!(queued_with(None).answer, None);
    assert_eq!(
        queued_with(Some(
            r#"{"data":{"id":"i","version":4},"flags":[1,2.5,null]}"#
        ))
        .answer,
        Some(JsonValue::from(
            serde_json::json!({ "data": { "id": "i", "version": 4 }, "flags": [1, 2.5, null] })
        ))
    );
    assert_eq!(
        queued_with(Some("<html>Bad Gateway</html>")).answer,
        Some(JsonValue::String("<html>Bad Gateway</html>".into()))
    );
    assert_eq!(
        queued_with(None).body,
        parsed(r#"{"properties":{"title":"t"}}"#)
    );
}

#[test]
fn a_validation_refusal_crosses_with_the_path_it_names() {
    let refusal = marfa_core::Refusal::read(
        "validation_error",
        Some(
            r#"{"error":{"code":"validation_error","message":"bad","details":{"field":"occurred_at","errors":[{"path":"occurred_at","message":"not a timestamp"}]}}}"#,
        ),
    );
    let (Some(Verdict::Refused { refusal }), false) =
        crossed(Some(marfa_core::Outcome::Refused(refusal)))
    else {
        panic!("the refusal did not cross");
    };
    assert_eq!(
        refusal.fields,
        vec![FieldRefusal {
            field: "occurred_at".into(),
            message: "not a timestamp".into()
        }]
    );
}
