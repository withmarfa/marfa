use serde_json::json;

use crate::scripted::Scripted;
use crate::stop_tests::{copy, holding_a_catalog};
use crate::{
    Completeness, Core, CoreError, ItemState, ListFilters, Sort, SortDirection, SortField, store,
};

/// Puts one item in the copy as the server listed it. The times are given
/// apart so every sort has a distinct order.
#[allow(clippy::too_many_arguments)]
fn held(
    core: &Core,
    id: &str,
    type_id: &str,
    state: &str,
    stamp: (&str, &str, &str),
    rank: Option<serde_json::Value>,
    tags: &[&str],
) {
    let conn = core.conn().unwrap();
    let catalog = crate::catalog::load(&conn).unwrap();
    let properties = match rank {
        Some(rank) => json!({ "title": id, "rank": rank }),
        None => json!({ "title": id }),
    };
    let mut row = store::testing::wire_item(id, type_id, state, stamp.2, properties);
    row.created_at = stamp.0.into();
    row.updated_at = stamp.1.into();
    // Rows last changed in April, a month after the item, with c and e changed at once.
    row.last_activity_at = match id {
        "c" => "2026-04-05T00:00:00Z".into(),
        _ => stamp.2.replace("-03-", "-04-"),
    };
    if state == "trashed" {
        row.trashed_at = Some(stamp.1.into());
    }
    crate::reach::set_listed(&conn, id, true).unwrap();
    let tags: Vec<String> = tags.iter().map(|tag| tag.to_string()).collect();
    store::put_server_item(&conn, &row, Some(&tags), &catalog).unwrap();
}

fn hydrating(core: &Core) {
    store::meta_set(
        &core.conn().unwrap(),
        store::META_HYDRATE_STATE,
        store::HYDRATE_IN_PROGRESS,
    )
    .unwrap();
}

type Row<'a> = (
    &'a str,
    &'a str,
    &'a str,
    (&'a str, &'a str, &'a str),
    Option<serde_json::Value>,
    &'a [&'a str],
);

/// The orders of created, updated and occurred times differ from each other and from the ids.
fn varied(server: &Scripted) -> std::sync::Arc<Core> {
    let core = copy(server);
    holding_a_catalog(&core);
    let rows: [Row; 9] = [
        (
            "a",
            "core.note",
            "active",
            (
                "2026-01-03T00:00:00Z",
                "2026-02-05T00:00:00Z",
                "2026-03-02T00:00:00Z",
            ),
            Some(json!(3)),
            &["x"],
        ),
        (
            "b",
            "core.note",
            "active",
            (
                "2026-01-01T00:00:00Z",
                "2026-02-01T00:00:00Z",
                "2026-03-09T00:00:00Z",
            ),
            Some(json!("beta")),
            &["x", "y"],
        ),
        (
            "c",
            "core.note",
            "active",
            (
                "2026-01-09T00:00:00Z",
                "2026-02-03T00:00:00Z",
                "2026-03-04T00:00:00Z",
            ),
            None,
            &[],
        ),
        (
            "d",
            "core.note",
            "active",
            (
                "2026-01-05T00:00:00Z",
                "2026-02-09T00:00:00Z",
                "2026-03-01T00:00:00Z",
            ),
            Some(json!(1)),
            &["y"],
        ),
        (
            "e",
            "core.note",
            "active",
            (
                "2026-01-07T00:00:00Z",
                "2026-02-07T00:00:00Z",
                "2026-03-05T00:00:00Z",
            ),
            Some(json!(3)),
            &["x"],
        ),
        (
            "f",
            "core.note",
            "archived",
            (
                "2026-01-02T00:00:00Z",
                "2026-02-02T00:00:00Z",
                "2026-03-06T00:00:00Z",
            ),
            Some(json!(2)),
            &["x"],
        ),
        (
            "g",
            "core.note",
            "trashed",
            (
                "2026-01-04T00:00:00Z",
                "2026-02-08T00:00:00Z",
                "2026-03-07T00:00:00Z",
            ),
            Some(json!(5)),
            &["x"],
        ),
        (
            "h",
            "core.note",
            "trashed",
            (
                "2026-01-06T00:00:00Z",
                "2026-02-04T00:00:00Z",
                "2026-03-08T00:00:00Z",
            ),
            None,
            &[],
        ),
        (
            "i",
            "core.note",
            "active",
            (
                "2026-01-08T00:00:00Z",
                "2026-02-06T00:00:00Z",
                "2026-03-03T00:00:00Z",
            ),
            Some(json!(true)),
            &["z"],
        ),
    ];
    for (id, type_id, state, stamp, rank, tags) in rows {
        held(&core, id, type_id, state, stamp, rank, tags);
    }
    core
}

fn sorted(field: SortField, direction: SortDirection) -> Option<Sort> {
    Some(Sort { field, direction })
}

fn row_ids(core: &Core, filters: &ListFilters, sort: Option<Sort>) -> Vec<String> {
    core.list(filters, sort)
        .unwrap()
        .rows
        .into_iter()
        .map(|item| item.id)
        .collect()
}

#[test]
fn list_ids_answers_the_ids_list_answers_in_its_order_for_every_sort_and_page() {
    let server = Scripted::start();
    let core = varied(&server);
    let sorts = [
        None,
        sorted(SortField::CreatedAt, SortDirection::Ascending),
        sorted(SortField::CreatedAt, SortDirection::Descending),
        sorted(SortField::UpdatedAt, SortDirection::Ascending),
        sorted(SortField::UpdatedAt, SortDirection::Descending),
        sorted(SortField::OccurredAt, SortDirection::Ascending),
        sorted(SortField::OccurredAt, SortDirection::Descending),
        sorted(SortField::TrashedAt, SortDirection::Ascending),
        sorted(SortField::TrashedAt, SortDirection::Descending),
        sorted(SortField::LastActivityAt, SortDirection::Ascending),
        sorted(SortField::LastActivityAt, SortDirection::Descending),
        sorted(
            SortField::property("rank").unwrap(),
            SortDirection::Ascending,
        ),
        sorted(
            SortField::property("rank").unwrap(),
            SortDirection::Descending,
        ),
    ];
    let scopes = [
        ListFilters::default(),
        ListFilters {
            all_states: true,
            ..Default::default()
        },
        ListFilters {
            states: Some(vec![ItemState::Trashed]),
            ..Default::default()
        },
        ListFilters {
            tags: vec!["x".into()],
            all_states: true,
            ..Default::default()
        },
    ];
    let pages = [
        (None, None),
        (Some(3), None),
        (Some(3), Some(2)),
        (None, Some(4)),
        (Some(2), Some(50)),
    ];
    let mut compared = 0;
    for scope in &scopes {
        for sort in &sorts {
            for (limit, offset) in pages {
                let filters = ListFilters {
                    limit,
                    offset,
                    ..scope.clone()
                };
                let listed = row_ids(&core, &filters, sort.clone());
                let ids = core.list_ids(&filters, sort.clone()).unwrap();
                assert_eq!(
                    ids.rows, listed,
                    "{filters:?} sorted {sort:?} answered other ids than list"
                );
                assert_eq!(ids.completeness, Completeness::Complete);
                compared += 1;
            }
        }
    }
    assert_eq!(compared, 4 * 13 * 5);
    // A witness that the comparison is not of empty lists or of one order.
    let all = ListFilters {
        all_states: true,
        ..Default::default()
    };
    let by_created = core
        .list_ids(&all, sorted(SortField::CreatedAt, SortDirection::Ascending))
        .unwrap()
        .rows;
    let by_updated = core
        .list_ids(&all, sorted(SortField::UpdatedAt, SortDirection::Ascending))
        .unwrap()
        .rows;
    assert_eq!(by_created.len(), 9);
    assert_ne!(by_created, by_updated);
}

#[test]
fn a_list_sorted_by_last_activity_breaks_ties_by_id_in_its_direction() {
    let server = Scripted::start();
    let core = varied(&server);
    let all = ListFilters {
        all_states: true,
        ..Default::default()
    };
    assert_eq!(
        row_ids(
            &core,
            &all,
            sorted(SortField::LastActivityAt, SortDirection::Ascending)
        ),
        ["d", "a", "i", "c", "e", "f", "g", "h", "b"]
    );
    assert_eq!(
        row_ids(
            &core,
            &all,
            sorted(SortField::LastActivityAt, SortDirection::Descending)
        ),
        ["b", "h", "g", "f", "e", "c", "i", "a", "d"]
    );
}

#[test]
fn list_ids_part_way_through_a_hydration_answers_what_has_arrived_marked_partial() {
    let server = Scripted::start();
    let core = varied(&server);
    hydrating(&core);

    let answer = core.list_ids(&ListFilters::default(), None).unwrap();

    assert_eq!(answer.completeness, Completeness::Partial);
    assert_eq!(
        answer.rows,
        row_ids(&core, &ListFilters::default(), None),
        "the partial answer is the rows that have arrived"
    );
    assert_eq!(answer.rows.len(), 6);
}

#[test]
fn list_ids_of_an_empty_copy_is_empty_and_complete() {
    let server = Scripted::start();
    let core = copy(&server);
    holding_a_catalog(&core);

    let answer = core.list_ids(&ListFilters::default(), None).unwrap();

    assert!(answer.rows.is_empty());
    assert_eq!(answer.completeness, Completeness::Complete);
}

#[test]
fn list_ids_refuses_what_list_refuses() {
    let server = Scripted::start();
    let core = varied(&server);
    let refused = |filters: &ListFilters, sort: Option<Sort>| {
        let listed = core.list(filters, sort.clone());
        let ids = core.list_ids(filters, sort);
        match (listed, ids) {
            (Err(listed), Err(ids)) => {
                assert!(matches!(listed, CoreError::Validation { .. }), "{listed:?}");
                assert_eq!(format!("{listed:?}"), format!("{ids:?}"));
            }
            (listed, ids) => panic!("list answered {listed:?} and list_ids {ids:?}"),
        }
    };
    refused(
        &ListFilters {
            types: Some(Vec::new()),
            ..Default::default()
        },
        None,
    );
    refused(
        &ListFilters {
            filter: Some("this is not a filter".into()),
            ..Default::default()
        },
        None,
    );
    refused(
        &ListFilters {
            updated_after: Some("2026-01-01T00:00:00Z".into()),
            ..Default::default()
        },
        sorted(SortField::CreatedAt, SortDirection::Ascending),
    );
}

#[test]
fn list_ids_reads_no_properties_or_body() {
    let server = Scripted::start();
    let core = varied(&server);
    // An item whose stored properties cannot be read is a refusal for `list`
    // and an id for `list_ids`: the id query never touches the column.
    core.conn()
        .unwrap()
        .execute(
            "UPDATE items SET properties = 'not json' WHERE id = 'a'",
            [],
        )
        .unwrap();

    assert!(core.list(&ListFilters::default(), None).is_err());
    let ids = core.list_ids(&ListFilters::default(), None).unwrap();

    assert!(ids.rows.contains(&"a".to_string()));
}

fn counted(core: &Core) -> Vec<(String, u64)> {
    core.list_tags()
        .unwrap()
        .rows
        .into_iter()
        .map(|count| (count.tag, count.count))
        .collect()
}

fn tag(name: &str, count: u64) -> (String, u64) {
    (name.to_string(), count)
}

const STAMP: (&str, &str, &str) = (
    "2026-01-01T00:00:00Z",
    "2026-01-01T00:00:00Z",
    "2026-01-01T00:00:00Z",
);

#[test]
fn list_tags_counts_the_tags_of_active_visible_items_by_count_then_tag() {
    let server = Scripted::start();
    let core = copy(&server);
    holding_a_catalog(&core);
    held(
        &core,
        "n1",
        "core.note",
        "active",
        STAMP,
        None,
        &["x", "y", "Zed"],
    );
    held(
        &core,
        "n2",
        "core.note",
        "active",
        STAMP,
        None,
        &["x", "alpha", "é"],
    );
    held(&core, "n3", "core.note", "active", STAMP, None, &["x", "y"]);
    held(&core, "bare", "core.note", "active", STAMP, None, &[]);
    held(
        &core,
        "old",
        "core.note",
        "archived",
        STAMP,
        None,
        &["x", "archived-only"],
    );
    held(
        &core,
        "gone",
        "core.note",
        "trashed",
        STAMP,
        None,
        &["x", "binned-only"],
    );
    held(
        &core,
        "view",
        "system.view",
        "active",
        STAMP,
        None,
        &["x", "system-only"],
    );
    held(
        &core,
        "mine",
        "app.vendor.thing",
        "active",
        STAMP,
        None,
        &["x", "app-only"],
    );
    held(
        &core,
        "pending",
        "core.note",
        "active",
        STAMP,
        None,
        &["unlisted-only"],
    );
    crate::reach::set_listed(&core.conn().unwrap(), "pending", false).unwrap();

    let answer = core.list_tags().unwrap();

    assert_eq!(answer.completeness, Completeness::Complete);
    assert_eq!(
        counted(&core),
        [
            tag("x", 3),
            tag("y", 2),
            tag("Zed", 1),
            tag("alpha", 1),
            tag("é", 1),
        ]
    );
}

#[test]
fn list_tags_part_way_through_a_hydration_is_marked_partial() {
    let server = Scripted::start();
    let core = varied(&server);
    hydrating(&core);

    let answer = core.list_tags().unwrap();

    assert_eq!(answer.completeness, Completeness::Partial);
    assert_eq!(
        counted(&core),
        [tag("x", 3), tag("y", 2), tag("z", 1)],
        "the active items that have arrived"
    );
}

#[test]
fn list_tags_of_an_empty_copy_or_one_with_no_tags_is_empty() {
    let server = Scripted::start();
    let core = copy(&server);
    holding_a_catalog(&core);
    assert!(counted(&core).is_empty());

    held(&core, "bare", "core.note", "active", STAMP, None, &[]);
    assert!(counted(&core).is_empty());
}
