use super::*;
use crate::queue::crossed;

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
    assert!(matches!(crossed(None), (None, false)));
    assert!(matches!(
        crossed(Some(O::Accepted)),
        (Some(Verdict::Accepted), false)
    ));
    assert!(matches!(
        crossed(Some(O::Merged { fields: vec!["title".into()] })),
        (Some(Verdict::Merged { fields }), false) if fields == ["title"]
    ));
    assert!(matches!(
        crossed(Some(O::Conflicted { sibling_id: Some("s".into()), fields: vec!["body".into()], conflicts: Vec::new() })),
        (Some(Verdict::Conflicted { sibling_id, fields, conflicts }), false) if sibling_id.as_deref() == Some("s") && fields == ["body"] && conflicts.is_empty()
    ));
    assert!(matches!(
        crossed(Some(O::Conflicted { sibling_id: None, fields: Vec::new(), conflicts: vec![marfa_core::RowConflict { row: "r".into(), column: "c".into() }] })),
        (Some(Verdict::Conflicted { sibling_id: None, conflicts, .. }), false) if conflicts.len() == 1 && conflicts[0].row == "r"
    ));
    let sized = marfa_core::Refusal::read(
        "This write is 5 bytes as a request.",
        Some(r#"{"request_limit":{"size":5,"limit":4}}"#),
    );
    assert!(matches!(
        crossed(Some(O::Refused(sized))),
        (Some(Verdict::Refused { refusal }), false)
            if refusal.code.is_none()
                && matches!(refusal.request_limit, Some(RequestLimit { size: 5, limit: 4 }))
    ));
    let refusal = marfa_core::Refusal::read(
        "item_not_found",
        Some(
            r#"{"error":{"code":"item_not_found","message":"gone","details":{"trashed":true,"grant":{"kind":"type","name":"core.note","level":"write"}}}}"#,
        ),
    );
    let (Some(Verdict::Refused { refusal }), false) = crossed(Some(O::Refused(refusal))) else {
        panic!("a refused outcome crossed as another verdict");
    };
    assert_eq!(refusal.code.as_deref(), Some("item_not_found"));
    assert!(refusal.trashed);
    assert_eq!(
        refusal.grant,
        Some(MissingGrant {
            kind: GrantKind::Type,
            name: "core.note".into(),
            level: GrantLevel::Write,
        })
    );
    for reason in marfa_core::BlockedReason::ALL {
        let (
            Some(Verdict::Blocked {
                reason: crossed,
                refusal: None,
            }),
            false,
        ) = crossed(Some(O::Blocked {
            reason,
            refusal: None,
        }))
        else {
            panic!("a blocked outcome crossed as another verdict");
        };
        assert_eq!(marfa_core::BlockedReason::from(crossed), reason);
    }
    assert!(
        matches!(crossed(Some(O::Waiting)), (None, true)),
        "a write held behind another crossed as a verdict"
    );
    assert!(matches!(
        crossed(Some(O::Dead)),
        (Some(Verdict::Dead), false)
    ));
}
