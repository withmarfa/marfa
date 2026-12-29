use super::*;
use crate::reads::filters;

#[test]
fn list_filters_cross_whole() {
    let crossed = filters(Some(ListFilters {
        types: Some(vec!["core.note".into(), "core.task".into()]),
        states: Some(vec![ItemState::Archived, ItemState::Trashed]),
        all_states: Some(true),
        tier: Some(Tier::Feed),
        tags: Some(vec!["a".into()]),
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
    }));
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
        all_states: Some(true),
        types: Some(vec!["core.note".into(), "core.task".into()]),
        tier: Some(Tier::Feed),
        tags: Some(vec!["a".into(), "b".into()]),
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
