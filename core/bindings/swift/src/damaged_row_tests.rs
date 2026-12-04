use super::*;
use crate::test_support::{copy_with_entries, draft, entries, entry_search, parsed, text};

#[test]
fn a_row_nested_past_the_depth_limit_crosses_flagged_in_a_listing_as_in_a_read_of_it() {
    let (_dir, path, core) = copy_with_entries();
    let mut ids = Vec::new();
    for title in ["kept", "deep"] {
        ids.push(
            core.create_item(draft(
                "app.test.entry",
                &format!(r#"{{"title":"{title}"}}"#),
            ))
            .unwrap()
            .item_id
            .unwrap(),
        );
    }
    let deep = (1..70).fold("null".to_string(), |inner, _| format!("[{inner}]"));
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE items SET properties = ?1 WHERE id = ?2",
            [format!(r#"{{"deep":{deep}}}"#).as_str(), ids[1].as_str()],
        )
        .unwrap();

    let listed = core.list(entries(), None).unwrap().items();
    assert_eq!(listed.len(), 2, "one deep row takes down the listing");
    let held = listed.iter().find(|item| item.id == ids[1]).unwrap();
    assert!(held.properties.members.is_empty());
    assert!(held.unreadable_properties.is_some());
    assert_eq!(Some(held), core.get(ids[1].clone()).unwrap().as_ref());
}

#[test]
fn a_row_with_unreadable_properties_crosses_flagged_and_does_not_fail_a_list_or_a_search() {
    let (_dir, path, core) = copy_with_entries();
    let mut ids = Vec::new();
    for title in ["kept zebra", "torn zebra", "bare zebra"] {
        ids.push(
            core.create_item(draft(
                "app.test.entry",
                &format!(r#"{{"title":"{title}"}}"#),
            ))
            .unwrap()
            .item_id
            .unwrap(),
        );
    }
    {
        let store = rusqlite::Connection::open(&path).unwrap();
        for (id, damage) in [(&ids[1], "{\"title\":"), (&ids[2], "[1]")] {
            store
                .execute(
                    "UPDATE items SET properties = ?1 WHERE id = ?2",
                    [damage, id.as_str()],
                )
                .unwrap();
        }
    }
    let by_creation = Sort {
        field: Some(SortField::CreatedAt),
        direction: Some(SortDirection::Ascending),
    };
    let listed = core.list(entries(), Some(by_creation)).unwrap().items();
    assert_eq!(listed.len(), 3);
    assert_eq!(listed[0].unreadable_properties, None);
    assert_eq!(text(&listed[0].properties), r#"{"title":"kept zebra"}"#);
    for damaged in &listed[1..] {
        assert!(damaged.properties.members.is_empty());
        assert!(damaged.unreadable_properties.is_some());
        assert_eq!(damaged.title, None);
        assert_eq!(
            damaged.state,
            ItemState::Active,
            "the rest of the row is as held"
        );
    }
    let hits = core
        .search("zebra".into(), entry_search(), 10)
        .unwrap()
        .hits;
    assert_eq!(hits.len(), 3);
    assert_eq!(
        hits.iter()
            .filter(|hit| hit.item.unreadable_properties.is_some())
            .count(),
        2
    );
    // A damaged row matches no property condition: a filtered list and a
    // filtered search leave it out and still answer.
    let filter = Some(r#"properties.title eq "kept zebra""#.to_string());
    let filtered = core
        .list(
            ListFilters {
                filter: filter.clone(),
                ..entries()
            },
            Some(Sort {
                field: Some(SortField::CreatedAt),
                direction: Some(SortDirection::Ascending),
            }),
        )
        .unwrap()
        .items();
    assert_eq!(
        filtered.iter().map(|i| i.id.clone()).collect::<Vec<_>>(),
        [ids[0].clone()]
    );
    let found = core
        .search(
            "zebra".into(),
            SearchFilters {
                filter,
                ..entry_search()
            },
            10,
        )
        .unwrap()
        .hits;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].item.id, ids[0]);

    let one = core.get(ids[1].clone()).unwrap().unwrap();
    assert!(one.unreadable_properties.is_some());
    assert_eq!(core.status().unwrap().items, 3);
}

#[test]
fn an_edges_properties_cross_both_ways_and_a_damaged_edge_is_flagged_not_fatal() {
    let (_dir, path, core) = copy_with_entries();
    let item = |title: &str| {
        core.create_item(draft(
            "app.test.entry",
            &format!(r#"{{"title":"{title}"}}"#),
        ))
        .unwrap()
        .item_id
        .unwrap()
    };
    let (reply, root, other) = (item("reply"), item("root"), item("other"));
    let thread = core
        .create_edge(EdgeDraft {
            from_id: reply.clone(),
            to_id: root.clone(),
            edge_type: "in-thread".into(),
            properties: parsed(r#"{"position":1}"#),
            id: None,
        })
        .unwrap()
        .edge_id
        .unwrap();
    let plain = core
        .create_edge(EdgeDraft {
            from_id: other.clone(),
            to_id: root.clone(),
            edge_type: "in-thread".into(),
            properties: JsonObject::default(),
            id: None,
        })
        .unwrap()
        .edge_id
        .unwrap();
    let from = core.edges_from(reply.clone()).unwrap();
    assert_eq!(text(&from[0].properties), r#"{"position":1}"#);
    assert_eq!(from[0].unreadable_properties, None);

    core.update_edge(
        thread.clone(),
        EdgeEdit {
            properties: parsed(r#"{"position":2}"#),
            base_version: 0,
            moves: None,
        },
    )
    .unwrap();
    assert_eq!(
        text(&core.edges_from(reply).unwrap()[0].properties),
        r#"{"position":2}"#
    );

    rusqlite::Connection::open(&path)
        .unwrap()
        .execute("UPDATE edges SET properties = '{' WHERE id = ?1", [&plain])
        .unwrap();
    let to = core.edges_to(root).unwrap();
    assert_eq!(to.len(), 2);
    let damaged = to.iter().find(|edge| edge.id == plain).unwrap();
    assert!(damaged.properties.members.is_empty());
    assert!(damaged.unreadable_properties.is_some());
    let sound = to.iter().find(|edge| edge.id == thread).unwrap();
    assert_eq!(sound.unreadable_properties, None);
    assert_eq!(core.edges_of_type("in-thread".into()).unwrap().len(), 2);
}
