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

fn every_read() -> Vec<(ListFilters, Option<Sort>)> {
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
    let mut reads = Vec::new();
    for scope in &scopes {
        for sort in &sorts {
            for (limit, offset) in pages {
                let filters = ListFilters {
                    limit,
                    offset,
                    ..scope.clone()
                };
                reads.push((filters, sort.clone()));
            }
        }
    }
    assert_eq!(reads.len(), 4 * 13 * 5);
    reads
}

#[test]
fn list_ids_answers_the_ids_list_answers_in_its_order_for_every_sort_and_page() {
    let server = Scripted::start();
    let core = varied(&server);
    for (filters, sort) in every_read() {
        let listed = row_ids(&core, &filters, sort.clone());
        let ids = core.list_ids(&filters, sort.clone()).unwrap();
        assert_eq!(
            ids.rows, listed,
            "{filters:?} sorted {sort:?} answered other ids than list"
        );
        assert_eq!(ids.completeness, Completeness::Complete);
    }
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

fn named(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|id| id.to_string()).collect()
}

#[test]
fn list_ids_among_answers_the_named_part_of_list_ids_for_every_sort_and_page() {
    let server = Scripted::start();
    let core = varied(&server);
    // Named twice, binned, archived, not held, and not as the copy writes it.
    let some = named(&["i", "g", "c", "g", "e", "f", "absent", "a", "B"]);
    let mut most = 0;
    for (filters, sort) in every_read() {
        let mut expected = core.list_ids(&filters, sort.clone()).unwrap().rows;
        expected.retain(|id| some.contains(id));
        let among = core.list_ids_among(&some, &filters, sort.clone()).unwrap();
        assert_eq!(among.ids, expected, "{filters:?} sorted {sort:?}");
        assert_eq!(
            among.everything,
            filters.limit.is_some() || filters.offset.is_some(),
            "{filters:?}"
        );
        assert_eq!(among.completeness, Completeness::Complete);
        most = most.max(among.ids.len());
    }
    assert_eq!(most, 6, "the witness: no list held all six the copy holds");
}

// A part on its host, and a tree: root over leaf and branch, branch over twig.
fn related(server: &Scripted) -> std::sync::Arc<Core> {
    let core = copy(server);
    holding_a_catalog(&core);
    for id in ["part", "host", "root", "leaf", "branch", "twig", "z"] {
        held(&core, id, "core.note", "active", STAMP, None, &[]);
    }
    let conn = core.conn().unwrap();
    for (from, to, edge_type) in [
        ("part", "host", "comments-on"),
        ("root", "leaf", "parent-of"),
        ("root", "branch", "parent-of"),
        ("branch", "twig", "parent-of"),
    ] {
        let edge = store::testing::wire_edge(to, from, to, edge_type);
        store::upsert_edge(&conn, &edge).unwrap();
    }
    drop(conn);
    core
}

#[test]
fn list_ids_among_finds_what_is_beneath_an_item_as_list_ids_does() {
    let server = Scripted::start();
    let core = related(&server);
    let every = named(&["part", "host", "root", "leaf", "branch", "twig", "z"]);
    let beneath = |root: &str| {
        let filters = ListFilters {
            beneath: Some(root.into()),
            ..Default::default()
        };
        let whole = core.list_ids(&filters, None).unwrap().rows;
        let among = core.list_ids_among(&every, &filters, None).unwrap();
        assert_eq!(among.ids, whole, "beneath {root}");
        whole.len()
    };
    assert_eq!(["root", "branch", "z", "absent"].map(beneath), [4, 2, 1, 0]);
    let cycle = store::testing::wire_edge("cycle", "twig", "root", "parent-of");
    store::upsert_edge(&core.conn().unwrap(), &cycle).unwrap();
    assert_eq!(["root", "branch", "z"].map(beneath), [4, 4, 1]);
}

#[test]
fn list_ids_among_says_everything_where_a_named_items_change_moves_one_not_named() {
    const BIN_HOST: &str = "UPDATE items SET state = 'trashed' WHERE id = 'host'";
    const LOSE_HOST: &str = "DELETE FROM items WHERE id = 'host'";
    const BIN_PART: &str = "UPDATE items SET state = 'trashed' WHERE id = 'part'";
    const MOVE_BRANCH: &str = "UPDATE edges SET from_id = 'z' WHERE to_id = 'branch'";
    const MOVE_LEAF: &str = "UPDATE edges SET from_id = 'z' WHERE to_id = 'leaf'";
    let plain = ListFilters::default;
    let filter = |text: &str| ListFilters {
        filter: Some(text.into()),
        ..plain()
    };
    let beneath = || ListFilters {
        beneath: Some("root".into()),
        ..plain()
    };
    let page = |limit, offset| ListFilters {
        limit,
        offset,
        ..plain()
    };
    let nested = "source eq \"none\" OR (part eq false AND tags not_exists)";
    for (id, change, filters, everything) in [
        ("host", BIN_HOST, filter("part eq true"), true),
        ("host", BIN_HOST, filter(nested), true),
        ("host", BIN_HOST, plain(), false),
        ("host", BIN_HOST, filter("edge[comments-on] exists"), false),
        ("part", BIN_PART, filter("part eq true"), false),
        ("branch", MOVE_BRANCH, beneath(), true),
        ("branch", MOVE_BRANCH, plain(), false),
        ("leaf", MOVE_LEAF, beneath(), false),
        ("host", BIN_HOST, page(Some(6), None), true),
        ("host", BIN_HOST, page(None, Some(6)), true),
    ] {
        let server = Scripted::start();
        let core = related(&server);
        let others = || {
            let mut ids = core.list_ids(&filters, None).unwrap().rows;
            ids.retain(|other| other != id);
            ids
        };
        let before = others();
        core.conn().unwrap().execute(change, []).unwrap();
        let among = core.list_ids_among(&named(&[id]), &filters, None).unwrap();
        assert_eq!(others() != before, everything, "{change} in {filters:?}");
        assert_eq!(among.everything, everything, "{change} in {filters:?}");
    }

    // A host the copy lets go of counts as out of the bin, so its part comes back.
    let server = Scripted::start();
    let core = related(&server);
    let parts = filter("part eq true");
    core.conn().unwrap().execute(BIN_HOST, []).unwrap();
    assert!(core.list_ids(&parts, None).unwrap().rows.is_empty());
    core.conn().unwrap().execute(LOSE_HOST, []).unwrap();
    assert_eq!(core.list_ids(&parts, None).unwrap().rows, ["part"]);
    let among = core
        .list_ids_among(&named(&["host"]), &parts, None)
        .unwrap();
    assert!(among.ids.is_empty() && among.everything);
}

#[test]
fn list_ids_among_takes_a_thousand_ids_and_refuses_more() {
    let server = Scripted::start();
    let core = varied(&server);
    let mut ids: Vec<String> = (0..999).map(|index| format!("absent-{index}")).collect();
    ids.push("a".into());
    let among = |ids: &[String]| core.list_ids_among(ids, &ListFilters::default(), None);
    assert_eq!(among(&ids).unwrap().ids, ["a"]);
    ids.push("a".into());
    assert!(matches!(
        among(&ids),
        Err(CoreError::Validation { code, message, .. })
            if code == "validation_error" && message == "Maximum 1000 ids per call"
    ));
    let none = among(&[]).unwrap();
    assert!(none.ids.is_empty() && !none.everything);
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
    let among = core
        .list_ids_among(&named(&["a", "g"]), &ListFilters::default(), None)
        .unwrap();
    assert_eq!(among.completeness, Completeness::Partial);
    assert_eq!(among.ids, ["a"]);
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
        let ids = core.list_ids(filters, sort.clone());
        let among = core.list_ids_among(&[], filters, sort);
        match (listed, ids, among) {
            (Err(listed), Err(ids), Err(among)) => {
                assert!(matches!(listed, CoreError::Validation { .. }), "{listed:?}");
                assert_eq!(format!("{listed:?}"), format!("{ids:?}"));
                assert_eq!(format!("{listed:?}"), format!("{among:?}"));
            }
            answers => panic!("one of the three answered: {answers:?}"),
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
