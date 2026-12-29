use super::*;
use crate::test_support::{draft, object};

#[test]
fn a_links_parts_and_candidates_cross_the_swift_boundary() {
    // An emoji is two UTF-16 units: positions count what NSString counts.
    let parts = link_parts("\u{1F600} [[Plan#Goals|the plan]]".into());
    assert_eq!(parts.len(), 1);
    assert_eq!((parts[0].start, parts[0].end), (3, 26));
    assert_eq!(parts[0].target, "Plan#Goals|the plan");
    assert_eq!(
        parts[0].name,
        LinkPart {
            text: "Plan".into(),
            start: 5,
            end: 9
        }
    );
    assert_eq!(parts[0].heading.as_ref().unwrap().text, "Goals");
    assert_eq!(parts[0].alias.as_ref().unwrap().text, "the plan");

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite").display().to_string();
    let core = Core::open(path, None, None, None).unwrap();
    let note = |title: &str| {
        core.create_item(Draft {
            state: None,
            capture_latitude: None,
            capture_longitude: None,
            edges: HashMap::new(),
            r#type: "core.note".into(),
            properties: object(serde_json::json!({ "title": title })),
            id: None,
            tags: Vec::new(),
            tier: None,
            source: None,
            source_id: None,
            occurred_at: None,
            base_version: None,
        })
        .unwrap()
        .item_id
        .unwrap()
    };
    let mut both = vec![note("Plan"), note("PLAN")];
    both.sort();
    let answers = core
        .link_candidates(None, vec!["plan".into(), both[0].clone(), "Café".into()])
        .unwrap();
    assert_eq!(answers[0].state, LinkState::Ambiguous);
    let mut listed = answers[0].candidates.clone();
    listed.sort();
    assert_eq!(listed, both);
    assert_eq!(answers[1].state, LinkState::Bound);
    assert_eq!(answers[1].item.as_ref(), Some(&both[0]));
    assert_eq!(answers[2].state, LinkState::Unresolved);
    assert!(answers[2].candidates.is_empty());
    assert!(matches!(
        core.link_candidates(Some("00000000-0000-4000-8000-000000000000".into()), vec![]),
        Err(MarfaError::NotFound { .. })
    ));
}

#[test]
fn list_filters_cross_whole() {
    let crossed: marfa_core::ListFilters = ListFilters {
        types: Some(vec!["core.note".into(), "core.task".into()]),
        states: Some(vec![ItemState::Archived, ItemState::Trashed]),
        all_states: true,
        tier: Some(Tier::Feed),
        tags: vec!["a".into()],
        occurred_after: Some("after".into()),
        occurred_before: Some("before".into()),
        source: Some("notes".into()),
        updated_after: Some("changed after".into()),
        updated_before: Some("changed before".into()),
        filter: Some("tags exists".into()),
        time_zone: Some("Europe/Paris".into()),
        beneath: Some("root".into()),
        limit: Some(3),
        offset: Some(4),
    }
    .into();
    assert_eq!(
        crossed,
        marfa_core::ListFilters {
            types: Some(vec!["core.note".into(), "core.task".into()]),
            states: Some(vec![
                marfa_core::ItemState::Archived,
                marfa_core::ItemState::Trashed,
            ]),
            all_states: true,
            tier: Some(marfa_core::Tier::Feed),
            tags: vec!["a".into()],
            occurred_after: Some("after".into()),
            occurred_before: Some("before".into()),
            source: Some("notes".into()),
            updated_after: Some("changed after".into()),
            updated_before: Some("changed before".into()),
            filter: Some("tags exists".into()),
            time_zone: Some("Europe/Paris".into()),
            beneath: Some("root".into()),
            limit: Some(3),
            offset: Some(4),
        }
    );
}

#[test]
fn search_filters_cross_whole() {
    let crossed: marfa_core::SearchFilters = SearchFilters {
        states: Some(vec![ItemState::Archived, ItemState::Trashed]),
        all_states: true,
        types: Some(vec!["core.note".into(), "core.task".into()]),
        tier: Some(Tier::Feed),
        tags: vec!["a".into(), "b".into()],
        source: Some("notes".into()),
        occurred_after: Some("after".into()),
        occurred_before: Some("before".into()),
        updated_after: Some("changed after".into()),
        updated_before: Some("changed before".into()),
        filter: Some("tags exists".into()),
        time_zone: Some("Europe/Paris".into()),
        beneath: Some("root".into()),
    }
    .into();
    assert_eq!(
        crossed,
        marfa_core::SearchFilters {
            states: Some(vec![
                marfa_core::ItemState::Archived,
                marfa_core::ItemState::Trashed,
            ]),
            all_states: true,
            types: Some(vec!["core.note".into(), "core.task".into()]),
            tier: Some(marfa_core::Tier::Feed),
            tags: vec!["a".into(), "b".into()],
            source: Some("notes".into()),
            occurred_after: Some("after".into()),
            occurred_before: Some("before".into()),
            updated_after: Some("changed after".into()),
            updated_before: Some("changed before".into()),
            filter: Some("tags exists".into()),
            time_zone: Some("Europe/Paris".into()),
            beneath: Some("root".into()),
        }
    );
}

#[test]
fn an_item_crosses_with_the_title_and_body_its_type_names() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite").display().to_string();
    let core = Core::open(path, None, None, None).unwrap();
    let event = core
        .create_item(draft(
            "core.event",
            r#"{"title":"Standup","description":"Daily","body":"not the body","starts_at":"2026-01-01T09:00:00Z"}"#,
        ))
        .unwrap()
        .item_id
        .unwrap();
    let held = core.get(event).unwrap().unwrap();
    assert_eq!(
        (held.title.as_deref(), held.body.as_deref()),
        (Some("Standup"), Some("Daily")),
        "an event's body was read from somewhere other than its description"
    );
    let listed = core
        .list(
            ListFilters::default(),
            Some(Sort {
                field: Some(SortField::CreatedAt),
                direction: Some(SortDirection::Descending),
            }),
        )
        .unwrap()
        .items();
    assert_eq!(listed[0].body.as_deref(), Some("Daily"));
}

#[test]
fn beside_updated_after_either_half_of_its_order_is_taken_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite").display().to_string();
    let core = Core::open(path, None, None, None).unwrap();
    core.create_item(draft("core.note", r#"{"body":"x"}"#))
        .unwrap();
    let after = || ListFilters {
        updated_after: Some("2000-01-01T00:00:00Z".into()),
        ..ListFilters::default()
    };
    for (field, direction, taken) in [
        (Some(SortField::UpdatedAt), None, true),
        (None, Some(SortDirection::Ascending), true),
        (Some(SortField::CreatedAt), None, false),
        (None, Some(SortDirection::Descending), false),
    ] {
        let name = format!("{field:?} {direction:?}");
        let listed = core.list(after(), Some(Sort { field, direction }));
        assert_eq!(listed.is_ok(), taken, "{name}: {listed:?}");
    }
}

#[test]
fn list_ids_and_list_tags_cross_the_swift_boundary() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite").display().to_string();
    let core = Core::open(path, None, None, None).unwrap();
    let note = |title: &str, tags: &[&str]| {
        let mut made = draft("core.note", &format!(r#"{{"title":"{title}"}}"#));
        made.tags = tags.iter().map(|tag| tag.to_string()).collect();
        core.create_item(made).unwrap().item_id.unwrap()
    };
    note("one", &["a", "b"]);
    note("two", &["a"]);
    let binned = note("three", &["a", "binned"]);
    core.delete_item(binned.clone()).unwrap();

    for direction in [SortDirection::Ascending, SortDirection::Descending] {
        let sort = || {
            Some(Sort {
                field: Some(SortField::CreatedAt),
                direction: Some(direction),
            })
        };
        let listed: Vec<String> = core
            .list(ListFilters::default(), sort())
            .unwrap()
            .items()
            .into_iter()
            .map(|item| item.id)
            .collect();
        let ids = core.list_ids(ListFilters::default(), sort()).unwrap();
        assert_eq!(ids.ids, listed);
        assert_eq!(ids.ids.len(), 2);
        assert_eq!(ids.completeness, Completeness::Complete);

        let mut named = listed.clone();
        named.sort();
        named.push(binned.clone());
        let page = ListFilters {
            limit: Some(1),
            ..ListFilters::default()
        };
        for (filters, held) in [(ListFilters::default(), 2), (page, 1)] {
            let among = core.list_ids_among(named.clone(), filters, sort()).unwrap();
            assert_eq!(among.ids, listed[..held]);
            assert_eq!(among.everything, held == 1);
            assert_eq!(among.completeness, Completeness::Complete);
        }
    }

    let tags = core.list_tags().unwrap();
    assert_eq!(
        tags.tags,
        [
            TagCount {
                tag: "a".into(),
                count: 2
            },
            TagCount {
                tag: "b".into(),
                count: 1
            },
        ],
        "a tag only the bin carries is not listed"
    );
    assert_eq!(tags.completeness, Completeness::Complete);

    assert!(matches!(
        core.list_ids(
            ListFilters {
                types: Some(Vec::new()),
                ..ListFilters::default()
            },
            None
        ),
        Err(MarfaError::Validation { .. })
    ));
}

#[test]
fn a_list_sorts_by_last_activity_and_each_item_crosses_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite").display().to_string();
    let core = Core::open(path, None, None, None).unwrap();
    let made = core
        .create_item(draft("core.note", r#"{"title":"first"}"#))
        .unwrap();
    let first = made.item_id.clone().unwrap();
    let second = core
        .create_item(draft("core.note", r#"{"title":"second"}"#))
        .unwrap()
        .item_id
        .unwrap();
    assert_eq!(
        core.get(first.clone()).unwrap().unwrap().last_activity_at,
        made.queued_at,
        "a waiting create shows the time it was queued"
    );
    for (direction, expected) in [
        (SortDirection::Ascending, [first.clone(), second.clone()]),
        (SortDirection::Descending, [second.clone(), first.clone()]),
    ] {
        let sort = || {
            Some(Sort {
                field: Some(SortField::LastActivityAt),
                direction: Some(direction),
            })
        };
        let listed: Vec<String> = core
            .list(ListFilters::default(), sort())
            .unwrap()
            .items()
            .into_iter()
            .map(|item| item.id)
            .collect();
        assert_eq!(listed, expected);
        assert_eq!(
            core.list_ids(ListFilters::default(), sort()).unwrap().ids,
            expected
        );
    }
}
