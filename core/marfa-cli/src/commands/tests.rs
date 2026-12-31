use std::path::PathBuf;

use serde_json::json;

use super::*;
use crate::remote::request::{Body, Method, Request};
use crate::values::{SortDirection, Tier};

fn query(request: &Request, key: &str) -> Option<String> {
    request
        .query
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.clone())
}

fn body(request: &Request) -> &serde_json::Value {
    match &request.body {
        Body::Json(value) => value,
        other => panic!("expected a JSON body, got {other:?}"),
    }
}

#[test]
fn a_listing_sends_only_the_filters_it_was_given() {
    let request = items::list_request(&items::ListArgs {
        types: vec!["core.note".into()],
        state: vec![StateFilter::Any],
        tags: vec!["a".into(), "b".into()],
        occurred_after: Some("2026-01-01T00:00:00Z".into()),
        page: PageArgs {
            all: false,
            limit: Some(5),
            cursor: Some("c1".into()),
        },
        ..Default::default()
    })
    .unwrap();
    assert_eq!(request.method, Method::Get);
    assert_eq!(request.path(), "/items");
    assert_eq!(query(&request, "type").as_deref(), Some("core.note"));
    assert_eq!(query(&request, "state").as_deref(), Some("any"));
    assert_eq!(query(&request, "tags").as_deref(), Some("a,b"));
    assert_eq!(query(&request, "limit").as_deref(), Some("5"));
    assert_eq!(query(&request, "cursor").as_deref(), Some("c1"));
    // An empty `source=` would match nothing.
    assert_eq!(query(&request, "source"), None);
    assert_eq!(query(&request, "tier"), None);
    assert_eq!(query(&request, "include"), None);
    let given = items::list_request(&items::ListArgs {
        source: Some("test/cli".into()),
        tier: Some(TierFilter::All),
        include: vec!["edges".into(), "metadata".into()],
        ..Default::default()
    })
    .unwrap();
    assert_eq!(query(&given, "source").as_deref(), Some("test/cli"));
    assert_eq!(query(&given, "tier").as_deref(), Some("all"));
    assert_eq!(query(&given, "include").as_deref(), Some("edges,metadata"));
}

#[test]
fn a_create_carries_the_properties_the_tags_and_only_the_fields_named() {
    let request = items::create_request(
        &items::CreateArgs {
            type_: "core.note".into(),
            properties: PropertyArgs {
                properties: Some(r#"{"title":"Hello"}"#.into()),
                props: vec!["status=draft".into()],
            },
            tags: vec!["inbox".into()],
            tier: Some(Tier::Feed),
            version: Some(3),
            idempotency: items::IdempotencyArgs {
                idempotency_key: Some("k1".into()),
            },
            ..Default::default()
        },
        None,
    )
    .unwrap();
    assert_eq!(request.method, Method::Post);
    assert_eq!(request.path(), "/items");
    assert_eq!(
        body(&request),
        &json!({
            "type": "core.note",
            "properties": { "title": "Hello", "status": "draft" },
            "tags": ["inbox"],
            "tier": "feed",
            "version": 3,
        })
    );
    assert!(
        request
            .headers
            .contains(&("Idempotency-Key".to_string(), "k1".to_string()))
    );
}

#[test]
fn a_create_only_create_sends_the_bulk_door_mode_and_a_plain_one_sends_none() {
    let create = |create_only| {
        items::create_request(
            &items::CreateArgs {
                type_: "core.note".into(),
                source_id: Some("row-1".into()),
                create_only,
                ..Default::default()
            },
            None,
        )
        .unwrap()
    };
    assert_eq!(
        body(&create(true)),
        &json!({ "type": "core.note", "source_id": "row-1", "mode": "create_only" })
    );
    assert_eq!(
        body(&create(false)),
        &json!({ "type": "core.note", "source_id": "row-1" })
    );
}

#[test]
fn a_property_given_both_ways_is_refused_rather_than_resolved() {
    let refused = PropertyArgs {
        properties: Some(r#"{"title":"one"}"#.into()),
        props: vec!["title=two".into()],
    }
    .read(None)
    .unwrap_err();
    assert!(refused.to_string().contains("title"), "{refused}");
    assert!(
        PropertyArgs {
            properties: Some("[1]".into()),
            props: vec![],
        }
        .read(None)
        .is_err(),
        "an array was accepted where the wire takes an object"
    );
}

#[test]
fn an_update_carries_the_version_and_asks_for_resolution_only_when_told() {
    let plain = items::update_request(
        &items::UpdateArgs {
            id: "i1".into(),
            version: 7,
            properties: PropertyArgs {
                properties: Some(r#"{"title":"new"}"#.into()),
                props: vec![],
            },
            ..Default::default()
        },
        None,
    )
    .unwrap();
    assert_eq!(plain.method, Method::Patch);
    assert_eq!(plain.path(), "/items/i1");
    assert_eq!(query(&plain, "conflict"), None);
    assert_eq!(
        body(&plain),
        &json!({ "version": 7, "properties": { "title": "new" } })
    );

    let resolved = items::update_request(
        &items::UpdateArgs {
            id: "i1".into(),
            version: 7,
            replace: true,
            source_id: Some("notes/new.md".into()),
            conflict: Some(items::Conflict::Auto),
            ..Default::default()
        },
        None,
    )
    .unwrap();
    assert_eq!(query(&resolved, "conflict").as_deref(), Some("auto"));
    assert_eq!(body(&resolved)["properties_mode"], "replace");
    assert_eq!(body(&resolved)["source_id"], "notes/new.md");
    // An empty object would clear everything under `--replace`.
    assert!(body(&resolved).get("properties").is_none());

    let cleared = items::update_request(
        &items::UpdateArgs {
            id: "i1".into(),
            version: 7,
            clear_properties: vec!["notes".into(), "due".into()],
            ..Default::default()
        },
        None,
    )
    .unwrap();
    assert_eq!(
        body(&cleared),
        &json!({ "version": 7, "clear_properties": ["notes", "due"] })
    );
    // The witness: no flag sends no list.
    assert!(body(&plain).get("clear_properties").is_none());
}

#[test]
fn tags_go_on_as_a_list_and_come_off_one_at_a_time() {
    let on = items::tag_request("i", &["a".into(), "b".into()], None);
    assert_eq!(on.method, Method::Post);
    assert_eq!(on.path(), "/items/i/tags");
    assert_eq!(body(&on), &json!({ "tags": ["a", "b"] }));
    let off = items::untag_request("i", "a", None);
    assert_eq!(off.method, Method::Delete);
    assert_eq!(off.path(), "/items/i/tags/a");
}

#[test]
fn an_item_edge_listing_names_the_direction_by_its_door() {
    let args = items::ItemEdgesArgs {
        id: "i".into(),
        type_: Some("references".into()),
        page: PageArgs::default(),
    };
    assert_eq!(items::edges_request(&args, false).path(), "/items/i/edges");
    assert_eq!(
        items::edges_request(&args, true).path(),
        "/items/i/backrefs"
    );
    assert_eq!(
        query(&items::edges_request(&args, false), "edge_type").as_deref(),
        Some("references")
    );
}

#[test]
fn an_item_history_pages_by_limit_and_cursor() {
    let bare = items::versions_request("i", &PageArgs::default());
    assert_eq!(bare.path(), "/items/i/versions");
    assert_eq!(query(&bare, "limit"), None);
    let page = PageArgs {
        all: false,
        limit: Some(2),
        cursor: Some("next".into()),
    };
    let paged = items::versions_request("i", &page);
    assert_eq!(query(&paged, "limit").as_deref(), Some("2"));
    assert_eq!(query(&paged, "cursor").as_deref(), Some("next"));

    let grouped = views::groups_request("v1", Some("Europe/Paris")).unwrap();
    assert_eq!(grouped.method, Method::Get);
    assert_eq!(grouped.path(), "/views/v1/groups");
    assert_eq!(
        query(&grouped, "time_zone").as_deref(),
        Some("Europe/Paris")
    );
}

#[test]
fn a_read_that_names_no_zone_sends_the_machines_own_where_it_counts_from_today() {
    // SAFETY: One process for each test, so nothing else reads the environment.
    unsafe { std::env::set_var("TZ", "Asia/Kathmandu") };
    let own = Some("Asia/Kathmandu");
    for (filter, asked, sent) in [
        (Some("updated_at gt today-7"), None, own),
        (Some("tags in [\"today\"]"), None, None),
        (Some("updated_at gt Today"), None, None),
        (None, None, None),
        (Some("updated_at gt today-7"), Some("UTC"), Some("UTC")),
        (None, Some("UTC"), Some("UTC")),
    ] {
        let (filter, time_zone) = (filter.map(str::to_string), asked.map(str::to_string));
        let listed = items::list_request(&items::ListArgs {
            filter: filter.clone(),
            time_zone: time_zone.clone(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(query(&listed, "time_zone").as_deref(), sent, "{filter:?}");
        let purge = items::bulk_action_request(&items::BulkActionCommand::Purge {
            confirm: None,
            filter: items::BulkFilterArgs {
                filter: filter.clone(),
                time_zone,
                ..Default::default()
            },
        })
        .unwrap();
        assert_eq!(
            body(&purge)["filter"]["time_zone"].as_str(),
            sent,
            "{filter:?}"
        );
    }
    let grouped = views::groups_request("v1", None).unwrap();
    assert_eq!(query(&grouped, "time_zone").as_deref(), own);
    let rows = rows::groups_request(&by_day(None)).unwrap();
    assert_eq!(body(&rows)["time_zone"].as_str(), own);
}

fn by_day(time_zone: Option<&str>) -> rows::GroupsArgs {
    rows::GroupsArgs {
        item: "i".into(),
        table: "lines".into(),
        groups: vec!["values.spent_at:day".into()],
        filter: None,
        time_zone: time_zone.map(str::to_string),
    }
}

#[test]
fn a_zone_with_no_name_is_a_usage_error_only_where_a_request_needs_one() {
    let relative = Some("updated_at gt today-7");
    // SAFETY: One process for each test, so nothing else reads the environment.
    unsafe { std::env::set_var("TZ", "UTC0") };
    assert_eq!(
        super::filter_zone(None, relative).unwrap().as_deref(),
        Some("UTC")
    );
    for rule in ["EST5", "CET-1CEST,M3.5.0,M10.5.0/3"] {
        // SAFETY: One process for each test, so nothing else reads the environment.
        unsafe { std::env::set_var("TZ", rule) };
        for refused in [
            super::filter_zone(None, relative).map(|_| ()),
            views::groups_request("v1", None).map(|_| ()),
            rows::groups_request(&by_day(None)).map(|_| ()),
        ] {
            let refused = refused.unwrap_err();
            assert!(matches!(refused, CliError::Usage(_)), "{rule}: {refused:?}");
            assert!(refused.to_string().contains("--time-zone"), "{refused}");
        }
        assert_eq!(
            super::filter_zone(None, Some("tags exists")).unwrap(),
            None,
            "{rule}"
        );
        let paris = Some("Europe/Paris");
        assert_eq!(
            super::filter_zone(paris, relative).unwrap().as_deref(),
            paris
        );
        assert!(rows::groups_request(&by_day(paris)).is_ok(), "{rule}");
    }
}

#[test]
fn a_bulk_action_wraps_the_filter_and_names_its_action() {
    let request = items::bulk_action_request(&items::BulkActionCommand::Transition {
        to: items::TransitionState::Trashed,
        filter: items::BulkFilterArgs {
            type_: Some("core.note".into()),
            tags: vec!["old".into()],
            dry_run: true,
            max_items: Some(10),
            ..Default::default()
        },
    })
    .unwrap();
    assert_eq!(request.path(), "/items/bulk-actions");
    assert_eq!(
        body(&request),
        &json!({
            "action": "transition",
            "state": "trashed",
            "filter": { "type": "core.note", "tags": ["old"] },
            "dry_run": true,
            "max_items": 10,
        })
    );
    let purge = items::bulk_action_request(&items::BulkActionCommand::Purge {
        confirm: Some("PURGE".into()),
        filter: items::BulkFilterArgs::default(),
    })
    .unwrap();
    assert_eq!(
        body(&purge),
        &json!({ "action": "purge", "confirm": "PURGE" })
    );
    let job =
        items::bulk_action_request(&items::BulkActionCommand::Job { id: "j".into() }).unwrap();
    assert_eq!(job.path(), "/items/bulk-actions/jobs/j");
    let cancel =
        items::bulk_action_request(&items::BulkActionCommand::Cancel { id: "j".into() }).unwrap();
    assert_eq!(cancel.method, Method::Post);
    assert_eq!(cancel.path(), "/items/bulk-actions/jobs/j/cancel");
}

#[test]
fn a_web_address_is_fetched_by_the_server_and_anything_else_is_a_file() {
    use std::path::Path;
    let stored = |file: &str| blobs::store_request(Path::new(file), None).unwrap();
    for address in [
        "https://files.example/a.pdf?x=1#top",
        "http://files.example",
        "HTTPS://files.example/a.pdf",
        "http://",
    ] {
        let request = stored(address);
        assert_eq!(request.path(), "/blobs/fetch", "{address}");
        assert_eq!(body(&request), &json!({ "url": address }));
        assert!(request.working.is_some(), "{address}");
    }
    for file in [
        "./http://files.example/a.pdf",
        "http:",
        "https:/files.example/a.pdf",
        "ftp://files.example/a.pdf",
        "docs/http://a.pdf",
    ] {
        let request = stored(file);
        assert_eq!(request.path(), "/blobs", "{file}");
        assert!(matches!(&request.body, Body::File { path, .. } if path == Path::new(file)));
    }
    assert!(matches!(
        blobs::store_request(Path::new("https://files.example/a"), Some("text/plain")),
        Err(crate::error::CliError::Usage(_))
    ));
}

#[test]
fn an_attachment_is_an_upload_a_file_item_and_an_edge() {
    let args = items::AttachArgs {
        id: "note".into(),
        file: PathBuf::from("diagram.png"),
        ..Default::default()
    };
    let mime_type = marfa_core::mime_type_for(&args.file, args.mime_type.as_deref());
    assert_eq!(mime_type, "image/png");
    let upload = items::upload_request(&args.file, &mime_type);
    assert_eq!(upload.method, Method::Post);
    assert_eq!(upload.path(), "/blobs");
    assert_eq!(
        upload.body,
        Body::File {
            path: PathBuf::from("diagram.png"),
            content_type: "image/png".into()
        }
    );
    let item = items::file_item_request(&args, &mime_type, "sha256:abc");
    assert_eq!(
        body(&item),
        &json!({
            "type": "core.file.image",
            "properties": { "blob_ref": "sha256:abc", "mime_type": "image/png", "title": "diagram.png" },
        })
    );
    let edge = items::attached_to_request("file-item", "note");
    assert_eq!(
        body(&edge),
        &json!({ "from_id": "file-item", "to_id": "note", "edge_type": "attached-to" })
    );
}

#[test]
fn a_file_added_on_its_own_is_a_file_item_with_its_tags_and_tier() {
    let args = items::AddArgs {
        file: PathBuf::from("talk.pptx"),
        tags: vec!["work".into(), "slides".into()],
        tier: Some(Tier::Feed),
        ..Default::default()
    };
    let mime_type = marfa_core::mime_type_for(&args.file, args.mime_type.as_deref());
    assert_eq!(
        mime_type,
        "application/vnd.openxmlformats-officedocument.presentationml.presentation"
    );
    let item = items::added_file_request(&args, &mime_type, "sha256:abc");
    assert_eq!(item.path(), "/items");
    assert_eq!(
        body(&item),
        &json!({
            "type": "core.file",
            "properties": { "blob_ref": "sha256:abc", "mime_type": mime_type, "title": "talk.pptx" },
            "tags": ["work", "slides"],
            "tier": "feed",
        })
    );
    let bare = items::added_file_request(
        &items::AddArgs {
            file: PathBuf::from("photo.jpeg"),
            title: Some("Harbor".into()),
            ..Default::default()
        },
        "image/jpeg",
        "sha256:abc",
    );
    assert_eq!(
        body(&bare),
        &json!({
            "type": "core.file.image",
            "properties": { "blob_ref": "sha256:abc", "mime_type": "image/jpeg", "title": "Harbor" },
        })
    );
}

#[test]
fn edges_are_created_between_two_items_and_updated_under_a_version() {
    let created = edges::create_request(&edges::EdgeCreateArgs {
        from: "a".into(),
        to: "b".into(),
        type_: "references".into(),
        properties: Some(r#"{"weight":1}"#.into()),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(created.path(), "/edges");
    assert_eq!(
        body(&created),
        &json!({ "from_id": "a", "to_id": "b", "edge_type": "references", "properties": { "weight": 1 } })
    );
    let updated = edges::update_request("e", Some(r#"{"weight":2}"#), (None, None), 4).unwrap();
    assert_eq!(updated.method, Method::Patch);
    assert_eq!(
        body(&updated),
        &json!({ "properties": { "weight": 2 }, "version": 4 })
    );
    let moved = edges::update_request("e", None, (None, Some("c".into())), 5).unwrap();
    assert_eq!(body(&moved), &json!({ "to_id": "c", "version": 5 }));
    assert_eq!(edges::delete_request("e", None).method, Method::Delete);
    assert!(edges::delete_request("e", None).query.is_empty());
    assert_eq!(
        edges::delete_request("e", Some(7)).query,
        vec![("version".to_string(), "7".to_string())]
    );
    let listed = edges::list_request(&edges::EdgeListArgs {
        type_: Some("about".into()),
        updated_after: Some("t".into()),
        ..Default::default()
    });
    assert_eq!(query(&listed, "edge_type").as_deref(), Some("about"));
    assert_eq!(query(&listed, "updated_after").as_deref(), Some("t"));
}

#[test]
fn a_whole_number_a_float_would_change_is_refused_at_every_door_that_sends_properties() {
    let refused = |error: CliError, what: &str| {
        let message = error.to_string();
        assert!(
            message.contains("Must be a whole number that Marfa serves back with the same digits"),
            "{what}: {message}"
        );
    };
    let text = r#"{"a":{"b":[9999999999999999999]}}"#;
    let expected = "a.b.0: Must be a whole number that Marfa serves back with the same digits, not 9999999999999999999, which it serves as 10000000000000000000. An integer field takes a whole number from -9007199254740991 to 9007199254740991, and a property that takes text takes it as a string.";
    let error = PropertyArgs {
        properties: Some(text.into()),
        props: vec![],
    }
    .read(None)
    .unwrap_err();
    assert!(error.to_string().contains(expected), "{error}");
    refused(
        items::create_request(
            &items::CreateArgs {
                type_: "core.note".into(),
                properties: PropertyArgs {
                    properties: Some(text.into()),
                    props: vec![],
                },
                ..Default::default()
            },
            None,
        )
        .unwrap_err(),
        "items create",
    );
    refused(
        edges::create_request(&edges::EdgeCreateArgs {
            from: "a".into(),
            to: "b".into(),
            type_: "references".into(),
            properties: Some(text.into()),
            ..Default::default()
        })
        .unwrap_err(),
        "edges create",
    );
    refused(
        edges::update_request("e", Some(text), (None, None), 1).unwrap_err(),
        "edges update",
    );
    refused(
        BodySource {
            body: Some(text.into()),
            ..Default::default()
        }
        .read()
        .unwrap_err(),
        "a body",
    );
    let folder = folders::SettingsArgs {
        defaults: Some(text.into()),
        ..Default::default()
    };
    refused(folder.read().unwrap_err(), "folder defaults");

    let scratch = tempfile::Builder::new()
        .prefix("marfa-cli-bulk-")
        .tempdir()
        .unwrap();
    let dir = scratch.path();
    let file = dir.join("items.json");
    std::fs::write(
        &file,
        r#"[{"type":"core.note","properties":{"n":1152921504606846976}}]"#,
    )
    .unwrap();
    let bulk = items::bulk_request(&items::BulkArgs {
        file: file.clone(),
        ..Default::default()
    });
    refused(bulk.unwrap_err(), "items bulk");

    let edges = dir.join("edges.json");
    for (text, expected) in [
        (
            r#"[{"from_id":"a","to_id":"b","edge_type":"references","properties":{"n":99999999999999999999999}}]"#,
            "0.properties.n: Must be a whole number that Marfa serves back with the same digits, not 99999999999999999999999, which it serves as 1e+23. An integer field takes a whole number from -9007199254740991 to 9007199254740991, and a property that takes text takes it as a string.",
        ),
        (
            r#"{"edges":[{"from_id":"a","to_id":"b","edge_type":"references","properties":{"n":-0}}]}"#,
            "edges.0.properties.n: Must be a whole number that Marfa serves back with the same digits, not -0, which it serves as 0. An integer field takes a whole number from -9007199254740991 to 9007199254740991, and a property that takes text takes it as a string.",
        ),
    ] {
        std::fs::write(&edges, text).unwrap();
        let bulk = edges::bulk_request(&edges::EdgeBulkArgs {
            file: edges.clone(),
            ..Default::default()
        });
        let error = bulk.unwrap_err().to_string();
        assert!(error.contains(expected), "{text}: {error}");
    }
    std::fs::write(
        &edges,
        r#"[{"from_id":"a","to_id":"b","edge_type":"references","properties":{"n":1152921504606847000,"m":1.5,"s":"99999999999999999999999"}}]"#,
    )
    .unwrap();
    let kept = edges::bulk_request(&edges::EdgeBulkArgs {
        file: edges.clone(),
        ..Default::default()
    });
    assert!(kept.is_ok(), "{kept:?}");

    // The witnesses: the same shapes with a number a float keeps, and a string.
    for ok in [
        r#"{"a":{"b":[1152921504606847000]}}"#,
        r#"{"a":"9999999999999999999","b":1.5}"#,
    ] {
        assert!(object(ok, "--properties").is_ok(), "{ok}");
    }
}

#[test]
fn a_search_sends_its_query_and_its_narrowing() {
    let request = search::request(&search::SearchArgs {
        query: "zebra crossing".into(),
        state: vec![StateFilter::Archived],
        tier: Some(TierFilter::All),
        source: Some("import".into()),
        updated_after: Some("2026-01-01T00:00:00Z".into()),
        updated_before: Some("2026-02-01T00:00:00Z".into()),
        sort: Some("updated_at".into()),
        direction: Some(SortDirection::Asc),
        page: PageArgs {
            all: false,
            limit: Some(3),
            cursor: Some("c6".into()),
        },
        ..Default::default()
    })
    .unwrap();
    assert_eq!(request.path(), "/search");
    assert_eq!(query(&request, "source").as_deref(), Some("import"));
    assert_eq!(
        query(&request, "updated_after").as_deref(),
        Some("2026-01-01T00:00:00Z")
    );
    assert_eq!(
        query(&request, "updated_before").as_deref(),
        Some("2026-02-01T00:00:00Z")
    );
    assert_eq!(query(&request, "sort").as_deref(), Some("updated_at"));
    assert_eq!(query(&request, "direction").as_deref(), Some("asc"));
    assert_eq!(query(&request, "q").as_deref(), Some("zebra crossing"));
    assert_eq!(query(&request, "state").as_deref(), Some("archived"));
    assert_eq!(query(&request, "tier").as_deref(), Some("all"));
    assert_eq!(query(&request, "limit").as_deref(), Some("3"));
    assert_eq!(query(&request, "cursor").as_deref(), Some("c6"));
}

#[test]
fn a_search_sort_is_sent_in_the_servers_spelling_or_refused_before_the_request() {
    use clap::Parser;
    #[derive(Debug, Parser)]
    struct Cli {
        #[command(flatten)]
        search: search::SearchArgs,
    }
    let sort_of = |sort: &str| {
        Cli::try_parse_from(["cli", "words", "--sort", sort])
            .map(|cli| cli.search.sort.unwrap())
            .map_err(|error| error.to_string())
    };
    for (typed, sent) in [
        ("relevance", "relevance"),
        ("created-at", "created_at"),
        ("updated-at", "updated_at"),
        ("occurred-at", "occurred_at"),
        ("last-activity-at", "last_activity_at"),
        ("properties.due_at", "properties.due_at"),
        ("properties.due_date", "properties.due_date"),
    ] {
        assert_eq!(sort_of(typed).as_deref(), Ok(sent), "{typed}");
    }
    for bad in [
        "title",
        "created_at",
        "occurred_at",
        "last_activity_at",
        "properties.",
        "properties.Due",
        "properties.due-date",
        "properties.a.b",
        "",
    ] {
        assert!(sort_of(bad).is_err(), "{bad}");
    }
}

#[test]
fn an_items_sort_takes_one_spelling_and_keeps_a_property_name_as_written() {
    use crate::values::parse_sort_field;
    use marfa_rules::query::SortField;
    for (typed, field) in [
        ("created-at", SortField::CreatedAt),
        ("updated-at", SortField::UpdatedAt),
        ("occurred-at", SortField::OccurredAt),
        ("last-activity-at", SortField::LastActivityAt),
        (
            "properties.due_date",
            SortField::Property("due_date".into()),
        ),
    ] {
        assert_eq!(parse_sort_field(typed), Ok(field), "{typed}");
    }
    for bad in ["created_at", "updated_at", "last_activity_at", "trashed-at"] {
        let error = parse_sort_field(bad).unwrap_err();
        assert!(error.contains("`last-activity-at`"), "{bad}: {error}");
    }
    // A property name is never rewritten: a hyphen is refused as the server refuses it.
    assert!(parse_sort_field("properties.due-date").is_err());
}

#[test]
fn an_extension_namespace_is_written_whole_and_must_be_an_object() {
    let written = extensions::write_request("i", "app.cursor", json!({ "at": 3 })).unwrap();
    assert_eq!(written.method, Method::Put);
    assert_eq!(written.path(), "/items/i/extensions/app.cursor");
    assert!(extensions::write_request("i", "app.cursor", json!([1])).is_err());
    assert_eq!(
        extensions::delete_request("i", "app.cursor").method,
        Method::Delete
    );
}

#[test]
fn tables_and_rows_are_reached_at_their_doors() {
    assert_eq!(tables::list_request("i").path(), "/items/i/tables");
    let list = rows::list_request(&rows::ListArgs {
        item: "i".into(),
        table: "lines".into(),
        filter: Some("values.amount gt 3".into()),
        sort: Some("values.amount".into()),
        direction: Some(crate::values::SortDirection::Desc),
        columns: Some("amount,memo".into()),
        page: PageArgs {
            all: false,
            limit: Some(5),
            cursor: Some("c".into()),
        },
    });
    assert_eq!(list.method, Method::Get);
    assert_eq!(list.path(), "/items/i/tables/lines/rows");
    for (key, value) in [
        ("columns", "amount,memo"),
        ("filter", "values.amount gt 3"),
        ("sort", "values.amount"),
        ("direction", "desc"),
        ("limit", "5"),
        ("cursor", "c"),
    ] {
        assert_eq!(query(&list, key).as_deref(), Some(value), "{key}");
    }
    let bare = rows::list_request(&rows::ListArgs {
        item: "i".into(),
        table: "lines".into(),
        ..Default::default()
    });
    assert_eq!(query(&bare, "filter"), None);
    assert_eq!(query(&bare, "columns"), None);
    let row = rows::get_request("i", "lines", "r", Some("memo"));
    assert_eq!(row.path(), "/items/i/tables/lines/rows/r");
    assert_eq!(query(&row, "columns").as_deref(), Some("memo"));
    assert_eq!(
        query(&rows::get_request("i", "lines", "r", None), "columns"),
        None
    );
    let totals = rows::totals_request("i", "lines", Some("values.kind eq \"food\""));
    assert_eq!(totals.path(), "/items/i/tables/lines/totals");
    assert_eq!(
        query(&totals, "filter").as_deref(),
        Some("values.kind eq \"food\"")
    );
    assert_eq!(
        query(&rows::totals_request("i", "lines", None), "filter"),
        None
    );
    let groups = rows::groups_request(&rows::GroupsArgs {
        item: "i".into(),
        table: "lines".into(),
        groups: vec!["values.kind".into(), "values.spent_at:month".into()],
        filter: Some("values.amount gt 1".into()),
        time_zone: Some("Europe/London".into()),
    })
    .unwrap();
    assert_eq!(groups.method, Method::Post);
    assert_eq!(groups.path(), "/items/i/tables/lines/groups");
    assert!(!groups.writes, "a read of groups announces no write");
    assert_eq!(
        body(&groups),
        &json!({
            "group": [{ "by": "values.kind" }, { "by": "values.spent_at", "bucket": "month" }],
            "filter": "values.amount gt 1",
            "time_zone": "Europe/London",
        })
    );
    let page = PageArgs {
        all: false,
        limit: Some(2),
        cursor: Some("c".into()),
    };
    let batches = rows::batches_request("i", "lines", &page);
    assert_eq!(batches.method, Method::Get);
    assert_eq!(batches.path(), "/items/i/tables/lines/batches");
    assert_eq!(query(&batches, "limit").as_deref(), Some("2"));
    assert_eq!(query(&batches, "cursor").as_deref(), Some("c"));
    let undo = rows::undo_request("i", "lines", "b");
    assert_eq!(undo.method, Method::Post);
    assert_eq!(undo.path(), "/items/i/tables/lines/batches/b/undo");
}

#[test]
fn a_row_write_is_one_batch_of_operations() {
    let batch = json!({ "operations": [{ "op": "delete", "id": "r" }] });
    let written = rows::write_request("i", "lines", batch.clone()).unwrap();
    assert_eq!(written.method, Method::Post);
    assert_eq!(written.path(), "/items/i/tables/lines/rows");
    assert_eq!(body(&written), &batch);
    for bad in [json!([]), json!({}), json!({ "operations": 1 })] {
        assert!(rows::write_request("i", "lines", bad).is_err());
    }
    let put = rows::put_request("i", "lines", Some("r"), r#"{"amount":1.5}"#).unwrap();
    assert_eq!(
        body(&put),
        &json!({ "operations": [{ "op": "put", "id": "r", "values": { "amount": 1.5 } }] })
    );
    let made = rows::put_request("i", "lines", None, "{}").unwrap();
    assert_eq!(
        body(&made),
        &json!({ "operations": [{ "op": "put", "values": {} }] })
    );
    let patch = rows::patch_request("i", "lines", "r", r#"{"memo":null}"#).unwrap();
    assert_eq!(
        body(&patch),
        &json!({ "operations": [{ "op": "patch", "id": "r", "values": { "memo": null } }] })
    );
    let delete = rows::delete_request("i", "lines", &["a".into(), "b".into()]).unwrap();
    assert_eq!(
        body(&delete),
        &json!({ "operations": [
            { "op": "delete", "id": "a" },
            { "op": "delete", "id": "b" },
        ] })
    );
    assert!(rows::put_request("i", "lines", None, "[1]").is_err());
    assert!(rows::patch_request("i", "lines", "r", "not json").is_err());
}

#[test]
fn every_row_write_takes_an_idempotency_key() {
    let key = |args: &[&str]| {
        let parsed = <crate::Cli as clap::Parser>::try_parse_from(args).unwrap();
        let crate::Command::Rows { command } = parsed.command else {
            panic!("not a rows command");
        };
        let idempotency = match command {
            rows::RowsCommand::Write { idempotency, .. }
            | rows::RowsCommand::Put { idempotency, .. }
            | rows::RowsCommand::Patch { idempotency, .. }
            | rows::RowsCommand::Delete { idempotency, .. }
            | rows::RowsCommand::Undo { idempotency, .. } => idempotency,
            _ => panic!("a read takes no key"),
        };
        let sent = idempotency.apply(rows::get_request("i", "t", "r", None));
        sent.headers
            .iter()
            .find(|(name, _)| name == "Idempotency-Key")
            .map(|(_, value)| value.clone())
    };
    let commands: [&[&str]; 5] = [
        &["marfa", "rows", "write", "i", "t", "--file", "-"],
        &["marfa", "rows", "put", "i", "t", "--values", "{}"],
        &["marfa", "rows", "patch", "i", "t", "r", "--values", "{}"],
        &["marfa", "rows", "delete", "i", "t", "r"],
        &["marfa", "rows", "undo", "i", "t", "b"],
    ];
    for command in commands {
        assert_eq!(key(command), None, "{command:?}");
        let mut keyed = command.to_vec();
        keyed.extend(["--idempotency-key", "k1"]);
        assert_eq!(key(&keyed).as_deref(), Some("k1"), "{command:?}");
    }
}

#[test]
fn a_refusal_for_one_row_names_the_column_not_the_batch_place() {
    let refusal = |message: &str, path: &str| CliError::Refused {
        status: 400,
        code: "validation_error".into(),
        message: message.into(),
        retry_after_seconds: None,
        request_id: None,
        details: Some(Box::new(json!({
            "operation": 0,
            "errors": [{ "path": path, "message": "Expected a number" }],
        }))),
    };
    let CliError::Refused {
        message, details, ..
    } = rows::for_one_row(refusal(
        "operations.0.values.amount: Expected a number",
        "/operations/0/values/amount",
    ))
    else {
        panic!("still a refusal");
    };
    assert_eq!(message, "values.amount: Expected a number");
    assert_eq!(
        details.as_deref(),
        Some(&json!({ "errors": [{ "path": "/values/amount", "message": "Expected a number" }] }))
    );
    let CliError::Refused {
        message, details, ..
    } = rows::for_one_row(refusal("operations.0: Not an object", "/operations/0"))
    else {
        panic!("still a refusal");
    };
    assert_eq!(message, "Not an object");
    assert_eq!(
        details.as_deref(),
        Some(&json!({ "errors": [{ "message": "Expected a number" }] }))
    );
    let CliError::Refused { message, .. } =
        rows::for_one_row(refusal("operations.07: odd", "/operations/07"))
    else {
        panic!("still a refusal");
    };
    assert_eq!(message, "operations.07: odd");
}

#[test]
fn types_are_reached_at_their_doors_and_a_forced_delete_says_so() {
    assert_eq!(types::get_request("core.note").path(), "/types/core.note");
    assert_eq!(types::register_request(json!({})).method, Method::Post);
    assert_eq!(
        types::replace_request("user.x", json!({})).method,
        Method::Put
    );
    assert_eq!(
        query(&types::delete_request("user.x", true, None), "force").as_deref(),
        Some("true")
    );
    assert_eq!(
        query(&types::delete_request("user.x", false, None), "force"),
        None
    );
    assert_eq!(
        query(
            &types::delete_request("user.x", false, Some("r1")),
            "revision"
        )
        .as_deref(),
        Some("r1")
    );
    assert_eq!(
        edge_types::register_request(json!({})).path(),
        "/edge-types"
    );
    assert_eq!(edge_types::delete_request("x").method, Method::Delete);
}

#[test]
fn a_type_move_posts_its_target_and_a_dry_run_reads() {
    let args = |dry_run, properties: Option<&str>| types::MoveArgs {
        from: "acme.deal".into(),
        to: "acme.contract".into(),
        dry_run,
        properties: properties.map(String::from),
        confirm: None,
    };
    let confirmed = types::move_request(&types::MoveArgs {
        confirm: Some("seen".into()),
        ..args(false, None)
    })
    .unwrap();
    assert_eq!(
        confirmed.body,
        Body::Json(json!({ "to": "acme.contract", "confirm": "seen" }))
    );
    let moved = types::move_request(&args(false, Some(r#"{"stage":"won"}"#))).unwrap();
    assert_eq!(moved.path(), "/types/acme.deal/move");
    assert!(moved.writes);
    assert_eq!(
        moved.body,
        Body::Json(json!({ "to": "acme.contract", "properties": { "stage": "won" } }))
    );
    let dry = types::move_request(&args(true, None)).unwrap();
    assert!(!dry.writes);
    assert_eq!(
        dry.body,
        Body::Json(json!({ "to": "acme.contract", "dry_run": true }))
    );
    assert!(types::move_request(&args(false, Some("[1]"))).is_err());
}

#[test]
fn a_type_move_that_left_the_old_type_in_use_says_why() {
    let job = |result: Value| json!({ "status": "completed", "result": result });
    assert_eq!(
        types::move_shortfall(
            "acme.deal",
            &job(json!({ "errored": 0, "remaining": 0, "settings_rewritten": true }))
        ),
        None
    );
    let written = types::move_shortfall(
        "acme.deal",
        &job(json!({ "errored": 0, "remaining": 1, "remaining_hidden": false, "settings_rewritten": false })),
    )
    .unwrap();
    assert!(
        written.contains("1 item you can see is still acme.deal"),
        "{written}"
    );
    let hidden = types::move_shortfall(
        "acme.deal",
        &job(json!({ "errored": 0, "remaining": 0, "remaining_hidden": true, "settings_rewritten": false })),
    )
    .unwrap();
    assert!(hidden.contains("your key can't see"), "{hidden}");
    let blocked = types::move_shortfall(
        "acme.deal",
        &job(json!({
            "errored": 0,
            "remaining": 0,
            "remaining_hidden": false,
            "settings_rewritten": false,
            "settings": [{ "kind": "view", "field": "query.filter", "reason": "not_permitted", "message": "Ask its maker." }],
        })),
    )
    .unwrap();
    assert!(blocked.contains("1 setting"), "{blocked}");
    let refused = types::move_shortfall(
        "acme.deal",
        &job(json!({
            "errored": 0,
            "remaining": 0,
            "remaining_hidden": false,
            "settings_rewritten": false,
            "settings": [{ "kind": "view", "id": "v1", "field": "query.types" }],
            "settings_error": { "code": "unknown_type", "message": "Unknown type: acme.contract" },
        })),
    )
    .unwrap();
    assert!(
        refused.contains("Unknown type: acme.contract. Deal with these"),
        "{refused}"
    );
    assert_eq!(
        types::setting_line(
            &json!({ "kind": "view", "field": "query.filter", "reason": "not_permitted", "message": "Ask its maker." })
        ),
        "view (one your key can't read) query.filter, not_permitted: Ask its maker."
    );
}

#[test]
fn a_key_is_minted_with_exactly_the_reach_named() {
    let inherited = keys::create_request(
        &keys::KeyCreateArgs {
            label: "laptop".into(),
            source: "laptop-1".into(),
            ..Default::default()
        },
        false,
    )
    .unwrap();
    assert_eq!(
        body(&inherited),
        &json!({ "label": "laptop", "source": "laptop-1" })
    );
    let narrowed = keys::create_request(
        &keys::KeyCreateArgs {
            label: "app".into(),
            source: "app-1".into(),
            maps: keys::PermissionMapArgs {
                permissions: vec![keys::Permission::KeysMint],
                type_permissions: vec!["core.note=write".into()],
                profile_permissions: vec!["*=read".into()],
                ..Default::default()
            },
            default_tier: Some(Tier::Feed),
            ..Default::default()
        },
        false,
    )
    .unwrap();
    assert_eq!(
        body(&narrowed),
        &json!({
            "label": "app",
            "source": "app-1",
            "permissions": ["keys.mint"],
            "type_permissions": { "core.note": "write" },
            "profile_permissions": { "*": "read" },
            "default_tier": "feed",
        })
    );
    let inert = keys::create_request(
        &keys::KeyCreateArgs {
            label: "inert".into(),
            source: "audit-1".into(),
            no_permissions: true,
            ..Default::default()
        },
        false,
    )
    .unwrap();
    assert_eq!(
        body(&inert),
        &json!({
            "label": "inert",
            "source": "audit-1",
            "permissions": [],
            "type_permissions": {},
            "extension_permissions": {},
            "edge_permissions": {},
            "metadata_permissions": {},
            "profile_permissions": {},
        })
    );
    let claiming = keys::create_request(
        &keys::KeyCreateArgs {
            label: "folder".into(),
            source: "laptop-2".into(),
            claims: keys::ClaimArgs {
                claims: vec!["notes".into(), "photos".into()],
                no_claims: false,
            },
            ..Default::default()
        },
        false,
    )
    .unwrap();
    assert_eq!(body(&claiming)["sources"], json!(["notes", "photos"]));
    let claiming_none = keys::create_request(
        &keys::KeyCreateArgs {
            label: "plain".into(),
            source: "laptop-3".into(),
            claims: keys::ClaimArgs {
                claims: vec![],
                no_claims: true,
            },
            ..Default::default()
        },
        false,
    )
    .unwrap();
    assert_eq!(body(&claiming_none)["sources"], json!([]));
    assert_eq!(body(&inherited).get("sources"), None);
    let reclaimed = keys::update_request(&keys::KeyUpdateArgs {
        id: "k".into(),
        claims: keys::ClaimArgs {
            claims: vec!["notes".into()],
            no_claims: false,
        },
        ..Default::default()
    })
    .unwrap();
    assert_eq!(body(&reclaimed), &json!({ "sources": ["notes"] }));
    let unclaimed = keys::update_request(&keys::KeyUpdateArgs {
        id: "k".into(),
        claims: keys::ClaimArgs {
            claims: vec![],
            no_claims: true,
        },
        ..Default::default()
    })
    .unwrap();
    assert_eq!(body(&unclaimed), &json!({ "sources": [] }));
    let narrowed = keys::update_request(&keys::KeyUpdateArgs {
        id: "k".into(),
        no_permissions: true,
        ..Default::default()
    })
    .unwrap();
    assert_eq!(
        body(&narrowed),
        &json!({
            "permissions": [],
            "type_permissions": {},
            "extension_permissions": {},
            "edge_permissions": {},
            "metadata_permissions": {},
            "profile_permissions": {},
        })
    );
    assert_eq!(keys::revoke_request("k").method, Method::Delete);
}

#[test]
fn a_key_update_can_empty_each_map_without_naming_other_reach() {
    let cases = [
        (
            "type_permissions",
            keys::KeyUpdateArgs {
                no_type_permissions: true,
                ..Default::default()
            },
        ),
        (
            "extension_permissions",
            keys::KeyUpdateArgs {
                no_extension_permissions: true,
                ..Default::default()
            },
        ),
        (
            "edge_permissions",
            keys::KeyUpdateArgs {
                no_edge_permissions: true,
                ..Default::default()
            },
        ),
        (
            "metadata_permissions",
            keys::KeyUpdateArgs {
                no_metadata_permissions: true,
                ..Default::default()
            },
        ),
        (
            "profile_permissions",
            keys::KeyUpdateArgs {
                no_profile_permissions: true,
                ..Default::default()
            },
        ),
    ];
    for (field, mut args) in cases {
        args.id = "key-id".into();
        let request = keys::update_request(&args).unwrap();
        assert_eq!(request.method, Method::Patch);
        assert_eq!(request.path(), "/keys/key-id");
        assert_eq!(body(&request), &json!({ (field): {} }));
    }
    let mixed = keys::update_request(&keys::KeyUpdateArgs {
        id: "key-id".into(),
        maps: keys::PermissionMapArgs {
            permissions: vec![keys::Permission::AuditRead],
            edge_permissions: vec!["references=write".into()],
            ..Default::default()
        },
        no_type_permissions: true,
        no_metadata_permissions: true,
        ..Default::default()
    })
    .unwrap();
    assert_eq!(
        body(&mixed),
        &json!({
            "permissions": ["audit.read"],
            "edge_permissions": { "references": "write" },
            "type_permissions": {},
            "metadata_permissions": {},
        })
    );
}

#[test]
fn an_expiry_is_named_as_a_time_or_as_a_duration_from_now() {
    // 2027-01-15T08:00:00Z.
    const NOW: u64 = 1_800_000_000;
    let expiry = |expires_in: Option<&str>, expires_at: Option<&str>| keys::ExpiryArgs {
        expires_in: expires_in.map(String::from),
        expires_at: expires_at.map(String::from),
    };
    let cases = [
        ("1s", "2027-01-15T08:00:01Z"),
        ("90m", "2027-01-15T09:30:00Z"),
        ("12h", "2027-01-15T20:00:00Z"),
        ("7d", "2027-01-22T08:00:00Z"),
        ("2w", "2027-01-29T08:00:00Z"),
        // Across a month, a year and a leap day.
        ("17d", "2027-02-01T08:00:00Z"),
        ("351d", "2028-01-01T08:00:00Z"),
        ("410d", "2028-02-29T08:00:00Z"),
    ];
    for (text, instant) in cases {
        assert_eq!(
            expiry(Some(text), None).instant(NOW).unwrap().as_deref(),
            Some(instant),
            "{text}"
        );
    }
    assert_eq!(
        expiry(None, Some("2030-01-31T12:00:00+02:00"))
            .instant(NOW)
            .unwrap()
            .as_deref(),
        Some("2030-01-31T12:00:00+02:00"),
        "a time is sent as written, for the server to read"
    );
    assert_eq!(expiry(None, None).instant(NOW).unwrap(), None);
    for bad in ["", "d", "7", "7 d", "7y", "1.5h", "-1d", "0d", "+7d", "7dd"] {
        assert!(
            matches!(
                expiry(Some(bad), None).instant(NOW),
                Err(crate::error::CliError::Invalid(_))
            ),
            "`{bad}` was taken as a duration"
        );
    }
    for far in ["18446744073709551615w", "9999999999d"] {
        assert!(
            expiry(Some(far), None).instant(NOW).is_err(),
            "`{far}` was taken as a duration"
        );
    }
}

#[test]
fn a_key_is_given_an_expiry_on_a_mint_and_on_an_update_and_loses_it_on_request() {
    let at = |text: &str| keys::ExpiryArgs {
        expires_in: None,
        expires_at: Some(text.into()),
    };
    let minted = keys::create_request(
        &keys::KeyCreateArgs {
            label: "script".into(),
            source: "script-1".into(),
            expiry: at("2030-01-31T12:00:00Z"),
            ..Default::default()
        },
        false,
    )
    .unwrap();
    assert_eq!(
        body(&minted),
        &json!({
            "label": "script",
            "source": "script-1",
            "expires_at": "2030-01-31T12:00:00Z",
        })
    );
    let relative = keys::create_request(
        &keys::KeyCreateArgs {
            label: "script".into(),
            source: "script-1".into(),
            expiry: keys::ExpiryArgs {
                expires_in: Some("7d".into()),
                expires_at: None,
            },
            ..Default::default()
        },
        false,
    )
    .unwrap();
    let sent = body(&relative)["expires_at"].as_str().unwrap();
    assert_eq!(sent.len(), 20, "{sent}");
    assert!(sent.ends_with('Z') && sent.as_bytes()[10] == b'T', "{sent}");

    let changed = keys::update_request(&keys::KeyUpdateArgs {
        id: "k".into(),
        expiry: at("2030-01-31T12:00:00Z"),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(
        body(&changed),
        &json!({ "expires_at": "2030-01-31T12:00:00Z" })
    );
    let cleared = keys::update_request(&keys::KeyUpdateArgs {
        id: "k".into(),
        no_expiry: true,
        ..Default::default()
    })
    .unwrap();
    assert_eq!(body(&cleared), &json!({ "expires_at": null }));
    let untouched = keys::update_request(&keys::KeyUpdateArgs {
        id: "k".into(),
        label: Some("renamed".into()),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(body(&untouched), &json!({ "label": "renamed" }));
}

#[test]
fn the_expiry_options_conflict_with_each_other() {
    use clap::Parser;

    let parse = |args: &[&str]| crate::Cli::try_parse_from(args);
    let create = ["marfa", "keys", "create", "--label", "l", "--source", "s"];
    for (extra, ok) in [
        (vec!["--expires-in", "7d"], true),
        (vec!["--expires-at", "2030-01-31T12:00:00Z"], true),
        (
            vec!["--expires-in", "7d", "--expires-at", "2030-01-31T12:00:00Z"],
            false,
        ),
    ] {
        let mut args = create.to_vec();
        args.extend(extra.iter());
        assert_eq!(parse(&args).is_ok(), ok, "{extra:?}");
    }
    let update = ["marfa", "keys", "update", "key-id"];
    for (extra, ok) in [
        (vec!["--expires-in", "7d"], true),
        (vec!["--no-expiry"], true),
        (vec!["--no-expiry", "--expires-in", "7d"], false),
        (
            vec!["--no-expiry", "--expires-at", "2030-01-31T12:00:00Z"],
            false,
        ),
    ] {
        let mut args = update.to_vec();
        args.extend(extra.iter());
        assert_eq!(parse(&args).is_ok(), ok, "{extra:?}");
    }
    let mut mint_with_clear = create.to_vec();
    mint_with_clear.push("--no-expiry");
    assert!(
        parse(&mint_with_clear).is_err(),
        "a mint has no expiry to clear"
    );
}

#[test]
fn a_map_clear_conflicts_with_replacement_and_global_clear() {
    use clap::Parser;

    for (clear, replacement, value) in [
        (
            "--no-type-permissions",
            "--type-permission",
            "core.note=read",
        ),
        (
            "--no-extension-permissions",
            "--extension-permission",
            "app.cursor=read",
        ),
        (
            "--no-edge-permissions",
            "--edge-permission",
            "references=read",
        ),
        (
            "--no-metadata-permissions",
            "--metadata-permission",
            "types=read",
        ),
        (
            "--no-profile-permissions",
            "--profile-permission",
            "username=read",
        ),
    ] {
        let parsed = crate::Cli::try_parse_from(["marfa", "keys", "update", "key-id", clear]);
        assert!(parsed.is_ok(), "{clear}: {parsed:?}");
        let conflict = crate::Cli::try_parse_from([
            "marfa",
            "keys",
            "update",
            "key-id",
            clear,
            replacement,
            value,
        ]);
        assert!(conflict.is_err(), "{clear} accepted {replacement}");
        let global = crate::Cli::try_parse_from([
            "marfa",
            "keys",
            "update",
            "key-id",
            clear,
            "--no-permissions",
        ]);
        assert!(global.is_err(), "{clear} accepted --no-permissions");
    }
    let mixed = crate::Cli::try_parse_from([
        "marfa",
        "keys",
        "update",
        "key-id",
        "--no-type-permissions",
        "--metadata-permission",
        "types=read",
    ]);
    assert!(
        mixed.is_ok(),
        "distinct maps should be independent: {mixed:?}"
    );
}

#[test]
fn the_instance_doors_are_reached_where_the_document_puts_them() {
    assert_eq!(config::get_request().path(), "/config");
    assert_eq!(config::replace_request(json!({})).method, Method::Put);
    assert_eq!(config::update_request(json!({})).method, Method::Patch);
    assert_eq!(config::settings_request().path(), "/config/settings");
    let check = config::check_address_request(json!({}));
    assert_eq!(check.method, Method::Post);
    assert_eq!(check.path(), "/config/address-check");
    let exported = export::request(&export::ExportArgs {
        types: vec!["core.note".into()],
        ..Default::default()
    })
    .unwrap();
    assert_eq!(exported.path(), "/export");
    assert!(exported.stream);
    assert_eq!(query(&exported, "format").as_deref(), Some("archive"));
    let audited = audit::request(&audit::AuditArgs {
        kind: Some("data".into()),
        query: Some("literal %_".into()),
        action: Some("item.create".into()),
        created_after: Some("t".into()),
        ..Default::default()
    });
    assert_eq!(audited.path(), "/audit");
    assert_eq!(query(&audited, "kind").as_deref(), Some("data"));
    assert_eq!(query(&audited, "q").as_deref(), Some("literal %_"));
    assert_eq!(query(&audited, "action").as_deref(), Some("item.create"));
    let streamed = events::request(&events::EventsArgs {
        types: vec!["core.note".into(), "core.task".into()],
        edges: Some(events::EdgeMode::None),
        cursor: Some("41".into()),
        cursor_fingerprint: Some("0123456789abcdef0123456789abcdef".into()),
        for_seconds: None,
    });
    assert_eq!(streamed.path(), "/events");
    assert!(streamed.stream);
    assert_eq!(
        query(&streamed, "type").as_deref(),
        Some("core.note,core.task")
    );
    assert_eq!(query(&streamed, "edges").as_deref(), Some("none"));
    assert!(
        streamed
            .headers
            .contains(&("Last-Event-ID".to_string(), "41".to_string()))
    );
    assert!(streamed.headers.contains(&(
        "X-Marfa-Cursor-Fingerprint".to_string(),
        "0123456789abcdef0123456789abcdef".to_string()
    )));
    let unchecked = events::request(&events::EventsArgs::default());
    assert!(
        unchecked
            .headers
            .contains(&("X-Marfa-Cursor-Fingerprint".to_string(), "none".to_string()))
    );
    assert!(!status::root_request().credential);
    assert!(!status::health_request().credential);
    assert!(status::stats_request().credential);
}

#[test]
fn webhooks_are_registered_with_their_events_and_paused_by_a_flag() {
    let created = webhooks::create_request(&webhooks::WebhookCreateArgs {
        delivery_url: "https://hooks.example/in".into(),
        events: vec!["item.created".into()],
        ..Default::default()
    });
    assert_eq!(
        body(&created),
        &json!({ "url": "https://hooks.example/in", "events": ["item.created"] })
    );
    let paused = webhooks::update_request(&webhooks::WebhookUpdateArgs {
        id: "w".into(),
        inactive: true,
        ..Default::default()
    });
    assert_eq!(body(&paused), &json!({ "active": false }));
    let guarded = webhooks::update_request(&webhooks::WebhookUpdateArgs {
        id: "w".into(),
        active: true,
        version: Some(3),
        ..Default::default()
    });
    assert_eq!(body(&guarded), &json!({ "active": true, "version": 3 }));
    assert_eq!(
        query(
            &webhooks::deliveries_request(
                "w",
                &PageArgs {
                    limit: Some(5),
                    cursor: Some("c".into()),
                    all: false,
                }
            ),
            "limit"
        )
        .as_deref(),
        Some("5")
    );
}

#[test]
fn redelivery_posts_without_a_body_or_minting() {
    let request = webhooks::redeliver_request("webhook id", "delivery/id");
    assert_eq!(request.method, Method::Post);
    assert_eq!(
        request.segments,
        [
            "webhooks",
            "webhook id",
            "deliveries",
            "delivery/id",
            "redeliver"
        ]
    );
    assert_eq!(request.body, Body::None);
    assert!(request.credential);
    assert!(!request.mints);
}

#[test]
fn blobs_are_fetched_as_a_stream_and_a_link_carries_its_ttl() {
    let download = blobs::download_request("sha256:abc");
    assert_eq!(download.path(), "/blobs/sha256:abc");
    assert!(download.stream);
    assert_eq!(
        query(&blobs::url_request("sha256:abc", Some(60)), "ttl_seconds").as_deref(),
        Some("60")
    );
}

#[test]
fn a_folder_takes_its_settings_from_json_and_flags_and_refuses_one_given_twice() {
    let created = folders::create_request(&folders::CreateArgs {
        settings: folders::SettingsArgs {
            body: Some(r#"{"query": {"types":["core.note"]}}"#.into()),
            title: Some("Project".into()),
            include: vec!["*.md".into()],
            first_placement: vec!["core.note=Notes".into()],
            full_pass_interval_seconds: Some(1800),
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap();
    assert_eq!(created.method, Method::Post);
    assert_eq!(created.path(), "/folders");
    assert_eq!(
        body(&created),
        &json!({
            "query": { "types": ["core.note"] },
            "title": "Project",
            "include": ["*.md"],
            "first_placement": { "core.note": "Notes" },
            "full_pass_interval_seconds": 1800,
        })
    );

    let changed = folders::update_request(&folders::UpdateArgs {
        id: "f1".into(),
        version: 3,
        settings: folders::SettingsArgs {
            ignore: vec!["drafts/".into()],
            ..Default::default()
        },
        idempotency: items::IdempotencyArgs {
            idempotency_key: Some("k1".into()),
        },
    })
    .unwrap();
    assert_eq!(changed.method, Method::Patch);
    assert_eq!(changed.path(), "/folders/f1");
    assert_eq!(
        body(&changed),
        &json!({ "ignore": ["drafts/"], "version": 3 })
    );
    assert!(
        changed
            .headers
            .iter()
            .any(|(name, value)| name == "Idempotency-Key" && value == "k1")
    );

    let revoked = folders::revoke_request("f1", &items::IdempotencyArgs::default());
    assert_eq!(revoked.method, Method::Post);
    assert_eq!(revoked.path(), "/folders/f1/revoke");
    assert_eq!(revoked.body, Body::None);

    let twice = folders::create_request(&folders::CreateArgs {
        settings: folders::SettingsArgs {
            body: Some(r#"{"title":"a"}"#.into()),
            title: Some("b".into()),
            ..Default::default()
        },
        ..Default::default()
    });
    assert!(matches!(twice, Err(CliError::Invalid(_))), "{twice:?}");
}

#[test]
fn a_view_takes_its_settings_from_json_and_flags_and_refuses_one_given_twice() {
    let created = views::create_request(&views::CreateArgs {
        settings: views::SettingsArgs {
            body: Some(r#"{"query":{"types":["core.task"]}}"#.into()),
            title: Some("Open tasks".into()),
            sort: Some(r#"[{"by":"title","direction":"asc"}]"#.into()),
            group: Some(r#"{"by":"tags"}"#.into()),
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap();
    assert_eq!(created.method, Method::Post);
    assert_eq!(created.path(), "/views");
    assert_eq!(
        body(&created),
        &json!({
            "query": { "types": ["core.task"] },
            "title": "Open tasks",
            "sort": [{ "by": "title", "direction": "asc" }],
            "group": { "by": "tags" },
        })
    );

    let changed = views::update_request(&views::UpdateArgs {
        id: "v1".into(),
        version: 2,
        settings: views::SettingsArgs {
            query: Some(r#"{"tier":"feed"}"#.into()),
            ..Default::default()
        },
        idempotency: items::IdempotencyArgs {
            idempotency_key: Some("k1".into()),
        },
    })
    .unwrap();
    assert_eq!(changed.method, Method::Patch);
    assert_eq!(changed.path(), "/views/v1");
    assert_eq!(
        body(&changed),
        &json!({ "query": { "tier": "feed" }, "version": 2 })
    );
    let cleared = views::update_request(&views::UpdateArgs {
        id: "v1".into(),
        version: 3,
        settings: views::SettingsArgs {
            group: Some("null".into()),
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap();
    assert_eq!(body(&cleared), &json!({ "group": null, "version": 3 }));
    assert!(
        changed
            .headers
            .iter()
            .any(|(name, value)| name == "Idempotency-Key" && value == "k1")
    );

    let deleted = views::delete_request(
        "v1",
        &items::IdempotencyArgs {
            idempotency_key: Some("k2".into()),
        },
    );
    assert_eq!(deleted.method, Method::Delete);
    assert_eq!(deleted.path(), "/views/v1");
    assert_eq!(deleted.body, Body::None);
    assert!(
        deleted
            .headers
            .iter()
            .any(|(name, value)| name == "Idempotency-Key" && value == "k2")
    );

    let read = views::get_request("v1");
    assert_eq!(read.method, Method::Get);
    assert_eq!(read.path(), "/items/v1");

    let listed = views::items_request("v1", &[], None, &PageArgs::default());
    assert_eq!(listed.method, Method::Get);
    assert_eq!(listed.path(), "/views/v1/items");
    assert_eq!(query(&listed, "limit"), None);
    assert_eq!(query(&listed, "cursor"), None);
    assert_eq!(query(&listed, "include"), None);
    let paged = views::items_request(
        "v1",
        &["display".into()],
        Some("Europe/Paris".into()),
        &PageArgs {
            all: false,
            limit: Some(5),
            cursor: Some("next".into()),
        },
    );
    assert_eq!(query(&paged, "limit").as_deref(), Some("5"));
    assert_eq!(query(&paged, "cursor").as_deref(), Some("next"));
    assert_eq!(query(&paged, "include").as_deref(), Some("display"));
    assert_eq!(query(&paged, "time_zone").as_deref(), Some("Europe/Paris"));

    let orphans = blobs::orphans_request(&PageArgs {
        all: false,
        limit: Some(3),
        cursor: Some("next".into()),
    });
    assert_eq!(orphans.path(), "/blobs/orphans");
    assert_eq!(query(&orphans, "limit").as_deref(), Some("3"));
    assert_eq!(query(&orphans, "cursor").as_deref(), Some("next"));
    assert_eq!(
        query(&blobs::orphans_request(&PageArgs::default()), "limit"),
        None
    );

    let twice = views::create_request(&views::CreateArgs {
        settings: views::SettingsArgs {
            body: Some(r#"{"title":"a"}"#.into()),
            title: Some("b".into()),
            ..Default::default()
        },
        ..Default::default()
    });
    assert!(matches!(twice, Err(CliError::Invalid(_))), "{twice:?}");

    let not_a_list = views::create_request(&views::CreateArgs {
        settings: views::SettingsArgs {
            sort: Some(r#"{"by":"title"}"#.into()),
            ..Default::default()
        },
        ..Default::default()
    });
    assert!(
        matches!(&not_a_list, Err(CliError::Invalid(message)) if message.contains("JSON array")),
        "{not_a_list:?}"
    );
    let not_an_object = views::create_request(&views::CreateArgs {
        settings: views::SettingsArgs {
            group: Some(r#"["tags"]"#.into()),
            ..Default::default()
        },
        ..Default::default()
    });
    assert!(
        matches!(&not_an_object, Err(CliError::Invalid(message)) if message.contains("--group")),
        "{not_an_object:?}"
    );
}

#[test]
fn a_connector_reports_a_run_whole() {
    let report = connectors::report_request(&connectors::ReportArgs {
        id: "c1".into(),
        outcome: connectors::Outcome::Failed,
        started_at: "2026-09-21T10:00:00Z".into(),
        finished_at: "2026-09-21T10:01:00Z".into(),
        summary: None,
        error: Some("the mailbox refused".into()),
    });
    assert_eq!(report.method, Method::Post);
    assert_eq!(report.path(), "/connectors/c1/runs");
    assert_eq!(
        report.body,
        Body::Json(json!({
            "outcome": "failed",
            "started_at": "2026-09-21T10:00:00Z",
            "finished_at": "2026-09-21T10:01:00Z",
            "error": "the mailbox refused",
        }))
    );

    let runs = connectors::runs_request(
        "c1",
        &PageArgs {
            all: false,
            limit: Some(5),
            ..Default::default()
        },
    );
    assert_eq!(runs.path(), "/connectors/c1/runs");
    assert_eq!(query(&runs, "limit").as_deref(), Some("5"));
    assert_eq!(
        query(
            &connectors::runs_request("c1", &PageArgs::default()),
            "limit"
        ),
        None
    );
}

#[test]
fn a_connector_makes_endpoints_and_reads_and_marks_its_deliveries() {
    let made = connectors::endpoint_create_request("c1", Some("github"), Some("X-GitHub-Delivery"));
    assert_eq!(made.method, Method::Post);
    assert_eq!(made.path(), "/connectors/c1/endpoints");
    assert_eq!(
        made.body,
        Body::Json(json!({ "label": "github", "duplicate_header": "X-GitHub-Delivery" }))
    );
    assert_eq!(
        connectors::endpoint_create_request("c1", None, None).body,
        Body::Json(json!({})),
        "absent fields are absent, not null"
    );

    let listed = connectors::deliveries_request(
        "c1",
        Some(connectors::DeliveryState::Any),
        Some("e1"),
        &PageArgs {
            all: false,
            limit: Some(10),
            cursor: Some("next".into()),
        },
    );
    assert_eq!(listed.path(), "/connectors/c1/deliveries");
    assert_eq!(query(&listed, "state").as_deref(), Some("any"));
    assert_eq!(query(&listed, "endpoint_id").as_deref(), Some("e1"));
    assert_eq!(query(&listed, "limit").as_deref(), Some("10"));
    assert_eq!(query(&listed, "cursor").as_deref(), Some("next"));
    let bare = connectors::deliveries_request("c1", None, None, &PageArgs::default());
    assert_eq!(query(&bare, "state"), None);
    assert_eq!(query(&bare, "cursor"), None);

    assert_eq!(
        connectors::delivery_body_request("c1", "d1").path(),
        "/connectors/c1/deliveries/d1/body"
    );

    let handled = connectors::handle_request(
        "c1",
        &["d1".into(), "d2".into()],
        connectors::DeliveryOutcome::Duplicate,
    );
    assert_eq!(handled.method, Method::Post);
    assert_eq!(handled.path(), "/connectors/c1/deliveries/handled");
    assert_eq!(
        handled.body,
        Body::Json(json!({ "ids": ["d1", "d2"], "outcome": "duplicate" }))
    );
}

#[test]
fn a_connector_holds_its_registration_and_keeps_its_state_and_agreements() {
    let held = connectors::hold_request("c1", "p1");
    assert_eq!(held.method, Method::Post);
    assert_eq!(held.path(), "/connectors/c1/hold");
    assert_eq!(held.body, Body::Json(json!({ "process": "p1" })));

    let released = connectors::release_request("c1", "p1");
    assert_eq!(released.method, Method::Delete);
    assert_eq!(released.path(), "/connectors/c1/hold");
    assert_eq!(query(&released, "process").as_deref(), Some("p1"));
    assert_eq!(released.body, Body::None);

    let put = connectors::state_put_request("c1", "p1", json!({ "cursor": "c" }), None).unwrap();
    assert_eq!(put.method, Method::Put);
    assert_eq!(put.path(), "/connectors/c1/state");
    assert_eq!(
        put.body,
        Body::Json(json!({ "process": "p1", "state": { "cursor": "c" } }))
    );
    let not_an_object = connectors::state_put_request("c1", "p1", json!([1]), None);
    assert!(
        matches!(not_an_object, Err(CliError::Invalid(_))),
        "{not_an_object:?}"
    );

    let written = connectors::agreements_write_request(
        "c1",
        "p1",
        json!({ "set": [{ "item_id": "i1", "waiting": true, "record": {} }], "clear": ["i2"] }),
    )
    .unwrap();
    assert_eq!(written.method, Method::Post);
    assert_eq!(written.path(), "/connectors/c1/agreements");
    assert_eq!(
        written.body,
        Body::Json(json!({
            "process": "p1",
            "set": [{ "item_id": "i1", "waiting": true, "record": {} }],
            "clear": ["i2"],
        }))
    );
    let not_a_batch = connectors::agreements_write_request("c1", "p1", json!("set"));
    assert!(
        matches!(not_a_batch, Err(CliError::Invalid(_))),
        "{not_a_batch:?}"
    );
    let named_twice =
        connectors::agreements_write_request("c1", "p1", json!({ "process": "p2", "clear": [] }));
    assert!(
        matches!(&named_twice, Err(CliError::Invalid(message)) if message.contains("--process")),
        "{named_twice:?}"
    );

    let found = connectors::agreements_lookup_request("c1", &["i1".into(), "i2".into()]);
    assert_eq!(found.method, Method::Post);
    assert_eq!(found.path(), "/connectors/c1/agreements/lookup");
    assert_eq!(found.body, Body::Json(json!({ "item_ids": ["i1", "i2"] })));

    let listed = connectors::agreements_list_request(
        "c1",
        Some(true),
        &PageArgs {
            all: false,
            limit: Some(10),
            cursor: Some("next".into()),
        },
    );
    assert_eq!(listed.method, Method::Get);
    assert_eq!(listed.path(), "/connectors/c1/agreements");
    assert_eq!(query(&listed, "waiting").as_deref(), Some("true"));
    assert_eq!(query(&listed, "limit").as_deref(), Some("10"));
    assert_eq!(query(&listed, "cursor").as_deref(), Some("next"));
    let every = connectors::agreements_list_request("c1", None, &PageArgs::default());
    assert_eq!(query(&every, "waiting"), None);
}

#[test]
fn restore_posts_the_archive_under_its_own_type() {
    let request = restore::request(&restore::RestoreArgs {
        file: PathBuf::from("/nowhere/archive.tar"),
    });
    assert_eq!(request.method, Method::Post);
    assert_eq!(request.path(), "/restore");
    assert!(
        request
            .headers
            .contains(&("Expect".to_string(), "100-continue".to_string()))
    );
    match &request.body {
        Body::File { path, content_type } => {
            assert_eq!(path, &PathBuf::from("/nowhere/archive.tar"));
            assert_eq!(content_type, "application/x-tar");
        }
        other => panic!("the archive is not sent as a file: {other:?}"),
    }
}

#[test]
fn backups_reach_their_doors_and_an_instance_and_a_name_are_one_path_segment_each() {
    let list = backups::request(&backups::BackupsCommand::List);
    assert_eq!(
        (list.method, list.path()),
        (Method::Get, "/backups".to_string())
    );
    let run = backups::request(&backups::BackupsCommand::Run);
    assert_eq!(
        (run.method, run.path()),
        (Method::Post, "/backups".to_string())
    );
    let adopt = backups::request(&backups::BackupsCommand::Folder {
        command: backups::FolderCommand::Adopt,
    });
    assert_eq!(
        (adopt.method, adopt.path()),
        (Method::Post, "/backups/folder/adopt".to_string())
    );
    let restore = backups::request(&backups::BackupsCommand::Restore {
        instance_id: "0190a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b".to_string(),
        name: "20261109T101530.250Z.json".to_string(),
        allow_missing_files: false,
    });
    assert_eq!(restore.method, Method::Post);
    assert!(
        restore
            .path()
            .starts_with("/backups/0190a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b/20261109T10")
            && restore.path().ends_with(".json/restore")
            && restore.path().matches('/').count() == 4,
        "{}",
        restore.path()
    );
}

#[test]
fn every_published_operation_has_a_command() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../openapi.json");
    let document: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display())),
    )
    .unwrap();
    let mut published: Vec<&str> = Vec::new();
    for (_, methods) in document["paths"].as_object().unwrap() {
        for (method, operation) in methods.as_object().unwrap() {
            if !["get", "post", "put", "patch", "delete"].contains(&method.as_str()) {
                continue;
            }
            published.push(operation["operationId"].as_str().unwrap());
        }
    }
    assert!(
        published.len() >= 60,
        "the document publishes {} operations, which is too few to be the whole of it",
        published.len()
    );
    let known: Vec<&str> = operations::OPERATIONS
        .iter()
        .map(|op| op.id)
        .chain(operations::NO_COMMAND.iter().map(|(id, _)| *id))
        .collect();
    let unknown: Vec<&&str> = published.iter().filter(|id| !known.contains(id)).collect();
    assert!(
        unknown.is_empty(),
        "published operations with no command: {unknown:?}"
    );
    let stale: Vec<&&str> = known.iter().filter(|id| !published.contains(id)).collect();
    assert!(
        stale.is_empty(),
        "entries naming operations the document no longer publishes: {stale:?}"
    );
    let mut seen: Vec<&str> = Vec::new();
    for operation in operations::OPERATIONS {
        assert!(
            !seen.contains(&operation.id),
            "{} appears twice in the table",
            operation.id
        );
        seen.push(operation.id);
    }
}

#[test]
fn every_mapped_command_parses() {
    use clap::CommandFactory;
    for operation in operations::OPERATIONS {
        let mut tree = crate::Cli::command();
        let mut here = &mut tree;
        for word in operation.command.split(' ') {
            here = here.find_subcommand_mut(word).unwrap_or_else(|| {
                panic!(
                    "{}: `marfa {}` names a subcommand the tree does not have ({word})",
                    operation.id, operation.command
                )
            });
        }
    }
}

mod dispatch {
    use super::*;
    use crate::commands::duplicate::IfDuplicate;
    use crate::door::{Answer, Door};
    use crate::output::Printer;
    use crate::remote::Remote;

    fn remote_at(door: &Door) -> Remote {
        Remote::keyed(&door.url, "marfa_k1_x").unwrap()
    }

    const QUIET: Printer = Printer { json: true };

    #[test]
    fn type_normalization_sends_the_declared_input_to_its_read_door() {
        let definition = json!({
            "id": "user.normalized",
            "fields": { "title": { "type": "string" } },
            "required": ["title"]
        });
        let door = Door::open(vec![Answer::json(
            "200 OK",
            r#"{"type":{},"registered_type":null,"resolved_type":null}"#,
        )]);
        types::run(
            types::TypesCommand::Normalize(BodySource {
                body: Some(definition.to_string()),
                ..Default::default()
            }),
            || Ok(remote_at(&door)),
            &QUIET,
        )
        .unwrap();
        let received = door.received();
        assert_eq!(received.len(), 1);
        assert_eq!(received[0].method(), "POST");
        assert_eq!(received[0].path(), "/types/normalize");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&received[0].body).unwrap(),
            definition
        );
    }

    #[test]
    fn a_key_made_by_a_credential_that_holds_keys_manage_is_the_owners() {
        let root = format!(
            r#"{{"name":"marfa","contract":{}}}"#,
            marfa_core::contract::CONTRACT_VERSION
        );
        let minted = r#"{"key":{"id":"k"},"secret":"marfa_k1_y"}"#;
        for (current, owners) in [
            (
                Answer::json("200 OK", r#"{"permissions":["keys.mint","keys.manage"]}"#),
                true,
            ),
            (
                Answer::json("200 OK", r#"{"permissions":["keys.mint"]}"#),
                false,
            ),
            (
                Answer::json(
                    "403 Forbidden",
                    r#"{"error":{"code":"forbidden","message":"An access token is not a key."}}"#,
                ),
                false,
            ),
        ] {
            let door = Door::open(vec![
                Answer::json("200 OK", &root),
                current,
                Answer::json("201 Created", minted),
            ]);
            keys::run(
                keys::KeysCommand::Create(keys::KeyCreateArgs {
                    label: "made".into(),
                    source: "made-1".into(),
                    ..Default::default()
                }),
                &remote_at(&door),
                &QUIET,
                &|_| {},
            )
            .unwrap();
            let received = door.received();
            let asked: Vec<String> = received
                .iter()
                .map(|r| format!("{} {}", r.method(), r.path()))
                .collect();
            assert_eq!(asked, ["GET /", "GET /keys/current", "POST /keys"]);
            let sent: serde_json::Value = serde_json::from_str(&received[2].body).unwrap();
            assert_eq!(
                sent.get("owner_key"),
                owners.then_some(&json!(true)),
                "{sent}"
            );
        }
    }

    #[test]
    fn a_delete_carries_the_idempotency_key_it_was_given() {
        let door = Door::open(vec![Answer::json("200 OK", r#"{"item":{"id":"i"}}"#)]);
        items::run(
            items::ItemsCommand::Trash {
                ids: vec!["i".into()],
                version: None,
                dry_run: false,
                digest: None,
                idempotency: items::IdempotencyArgs {
                    idempotency_key: Some("once".into()),
                },
            },
            &remote_at(&door),
            &QUIET,
        )
        .unwrap();
        let received = door.received();
        assert_eq!(received[0].method(), "DELETE");
        assert_eq!(received[0].path(), "/items/i");
        assert_eq!(received[0].header("idempotency-key"), Some("once"));
    }

    #[test]
    fn a_dry_run_delete_asks_for_the_trash_preview_of_every_id_and_moves_nothing() {
        let door = Door::open(vec![Answer::json(
            "200 OK",
            r#"{"items":[],"count":2,"digest":"d"}"#,
        )]);
        items::run(
            items::ItemsCommand::Trash {
                ids: vec!["i".into(), "j".into()],
                version: None,
                dry_run: true,
                digest: None,
                idempotency: items::IdempotencyArgs {
                    idempotency_key: None,
                },
            },
            &remote_at(&door),
            &QUIET,
        )
        .unwrap();
        let received = door.received();
        assert_eq!(received.len(), 1);
        assert_eq!(received[0].method(), "POST");
        assert_eq!(received[0].path(), "/items/trash-preview");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&received[0].body).unwrap(),
            serde_json::json!({ "ids": ["i", "j"] })
        );
    }

    #[test]
    fn a_delete_of_several_ids_trashes_them_in_one_request_with_the_digest() {
        use clap::Parser;
        let digest = "a".repeat(64);
        let cli =
            crate::Cli::try_parse_from(["marfa", "items", "trash", "i", "j", "--digest", &digest])
                .unwrap();
        let crate::Command::Items { command } = cli.command else {
            panic!("not an items command");
        };
        let door = Door::open(vec![Answer::json("200 OK", r#"{"ok":true}"#)]);
        items::run(command, &remote_at(&door), &QUIET).unwrap();
        let received = door.received();
        assert_eq!(received.len(), 1);
        assert_eq!(received[0].method(), "POST");
        assert_eq!(received[0].path(), "/items/trash");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&received[0].body).unwrap(),
            serde_json::json!({ "ids": ["i", "j"], "digest": digest })
        );
        assert!(
            crate::Cli::try_parse_from([
                "marfa",
                "items",
                "trash",
                "i",
                "--dry-run",
                "--digest",
                "abc"
            ])
            .is_err()
        );
        assert!(crate::Cli::try_parse_from(["marfa", "items", "trash"]).is_err());
    }

    #[test]
    fn a_dry_run_trash_refuses_an_idempotency_key() {
        use clap::Parser;
        let line = |flags: &[&'static str]| {
            let mut argv = vec!["marfa", "items", "trash", "i"];
            argv.extend_from_slice(flags);
            crate::Cli::try_parse_from(argv)
        };
        // The witness: the same command without the dry run takes the key.
        assert!(line(&["--idempotency-key", "once"]).is_ok());
        assert!(line(&["--dry-run", "--idempotency-key", "once"]).is_err());
        assert!(line(&["--dry-run", "--version", "2"]).is_err());
    }

    #[test]
    fn a_version_goes_to_the_one_door_that_names_it_and_is_refused_beside_several_ids() {
        use clap::Parser;
        let sent = |argv: &[&str], answers: usize| {
            let cli = crate::Cli::try_parse_from(argv).unwrap();
            let crate::Command::Items { command } = cli.command else {
                panic!("not an items command");
            };
            let door = Door::open(
                (0..answers)
                    .map(|_| Answer::json("200 OK", r#"{"id":"i"}"#))
                    .collect(),
            );
            let ran = items::run(command, &remote_at(&door), &QUIET);
            (ran, door.received())
        };
        for (argv, method, path) in [
            (
                ["marfa", "items", "trash", "i", "--version", "3"],
                "DELETE",
                "/items/i?version=3",
            ),
            (
                ["marfa", "items", "restore", "i", "--version", "3"],
                "POST",
                "/items/i/restore?version=3",
            ),
            (
                ["marfa", "items", "purge", "i", "--version", "3"],
                "POST",
                "/items/i/purge?version=3",
            ),
        ] {
            let (ran, received) = sent(&argv, 1);
            ran.unwrap();
            assert_eq!(received[0].method(), method, "{argv:?}");
            assert_eq!(received[0].path(), path, "{argv:?}");
        }
        let (ran, received) = sent(&["marfa", "items", "trash", "i"], 1);
        ran.unwrap();
        assert_eq!(received[0].path(), "/items/i");
        let (ran, received) = sent(&["marfa", "items", "trash", "i", "j", "--version", "3"], 0);
        assert!(matches!(ran, Err(CliError::Usage(_))));
        assert!(received.is_empty());
    }

    #[test]
    fn trash_named_sends_each_item_with_the_version_after_its_at() {
        use clap::Parser;
        let cli =
            crate::Cli::try_parse_from(["marfa", "items", "trash-named", "i@3", "j"]).unwrap();
        let crate::Command::Items { command } = cli.command else {
            panic!("not an items command");
        };
        let door = Door::open(vec![Answer::json("200 OK", r#"{"ok":true}"#)]);
        items::run(command, &remote_at(&door), &QUIET).unwrap();
        let received = door.received();
        assert_eq!(received[0].method(), "POST");
        assert_eq!(received[0].path(), "/items/trash-named");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&received[0].body).unwrap(),
            serde_json::json!({ "items": [{ "id": "i", "version": 3 }, { "id": "j" }] })
        );
        for argv in [
            vec!["marfa", "items", "trash-named"],
            vec!["marfa", "items", "trash-named", "i@0"],
            vec!["marfa", "items", "trash-named", "i@now"],
        ] {
            assert!(crate::Cli::try_parse_from(&argv).is_err(), "{argv:?}");
        }
    }

    #[test]
    fn tags_are_added_removed_and_replaced_under_one_group_in_one_order() {
        use clap::Parser;
        for argv in [
            ["marfa", "items", "tags", "add", "i", "t"],
            ["marfa", "items", "tags", "remove", "i", "t"],
            ["marfa", "items", "tags", "replace", "i", "t"],
        ] {
            assert!(crate::Cli::try_parse_from(argv).is_ok(), "{argv:?}");
        }
        // Replacing with no tag clears them; adding with none is refused.
        assert!(crate::Cli::try_parse_from(["marfa", "items", "tags", "replace", "i"]).is_ok());
        assert!(crate::Cli::try_parse_from(["marfa", "items", "tags", "add", "i"]).is_err());
        for old in [
            ["marfa", "items", "tag", "i", "t"],
            ["marfa", "metadata", "tags", "i", "t"],
        ] {
            assert!(crate::Cli::try_parse_from(old).is_err(), "{old:?}");
        }
    }

    #[test]
    fn a_tag_write_names_the_version_it_was_given() {
        use clap::Parser;
        let tags = r#"{"tags":[]}"#;
        let door = Door::open(vec![
            Answer::json("200 OK", tags),
            Answer::json("200 OK", tags),
        ]);
        for args in [
            ["marfa", "items", "tags", "add", "i", "a", "--version", "3"].as_slice(),
            [
                "marfa",
                "items",
                "tags",
                "remove",
                "i",
                "a",
                "--version",
                "3",
            ]
            .as_slice(),
        ] {
            let crate::Command::Items { command } =
                crate::Cli::try_parse_from(args).unwrap().command
            else {
                panic!("not an items command");
            };
            items::run(command, &remote_at(&door), &QUIET).unwrap();
        }
        let received = door.received();
        assert_eq!(received[0].path(), "/items/i/tags?version=3");
        assert_eq!(received[1].path(), "/items/i/tags/a?version=3");
    }

    #[test]
    fn the_tags_are_read_to_the_last_page() {
        let door = Door::open(vec![
            Answer::json(
                "200 OK",
                r#"{"data":[{"tag":"a","count":2}],"next_cursor":"after-a"}"#,
            ),
            Answer::json(
                "200 OK",
                r#"{"data":[{"tag":"b","count":1}],"next_cursor":null}"#,
            ),
        ]);
        super::super::tags::run(&remote_at(&door), &QUIET).unwrap();
        let received = door.received();
        assert_eq!(received[0].path(), "/tags");
        assert_eq!(received[1].path(), "/tags?cursor=after-a");
    }

    #[test]
    fn a_tag_metadata_or_extension_write_carries_the_idempotency_key_it_was_given() {
        let key = |value: &str| items::IdempotencyArgs {
            idempotency_key: Some(value.into()),
        };
        let tags = r#"{"tags":[]}"#;
        let door = Door::open(vec![
            Answer::json("200 OK", tags),
            Answer::json("200 OK", tags),
            Answer::json("200 OK", tags),
            Answer::json("200 OK", r#"{"data":[]}"#),
            Answer::json("200 OK", r#"{"data":[]}"#),
        ]);
        let remote = remote_at(&door);
        items::run(
            items::ItemsCommand::Tags {
                command: items::ItemTagsCommand::Add {
                    id: "i".into(),
                    tags: vec!["a".into()],
                    version: None,
                    idempotency: key("tag"),
                },
            },
            &remote,
            &QUIET,
        )
        .unwrap();
        items::run(
            items::ItemsCommand::Tags {
                command: items::ItemTagsCommand::Remove {
                    id: "i".into(),
                    tag: "a".into(),
                    version: None,
                    idempotency: key("untag"),
                },
            },
            &remote,
            &QUIET,
        )
        .unwrap();
        items::run(
            items::ItemsCommand::Tags {
                command: items::ItemTagsCommand::Replace {
                    id: "i".into(),
                    tags: vec!["a".into()],
                    idempotency: key("replace"),
                },
            },
            &remote,
            &QUIET,
        )
        .unwrap();
        extensions::run(
            extensions::ExtensionsCommand::Write {
                id: "i".into(),
                namespace: "app.cursor".into(),
                body: BodySource {
                    file: None,
                    body: Some(r#"{"at":3}"#.into()),
                },
                read: extensions::ReadRevisionArgs {
                    read_revision: Some("absent".into()),
                },
                idempotency: key("write"),
            },
            &remote,
            &QUIET,
        )
        .unwrap();
        extensions::run(
            extensions::ExtensionsCommand::Delete {
                id: "i".into(),
                namespace: "app.cursor".into(),
                read: extensions::ReadRevisionArgs {
                    read_revision: None,
                },
                idempotency: key("delete"),
            },
            &remote,
            &QUIET,
        )
        .unwrap();
        let sent: Vec<_> = door
            .received()
            .iter()
            .map(|request| {
                (
                    request.method().to_string(),
                    request.path().to_string(),
                    request.header("idempotency-key").map(str::to_string),
                )
            })
            .collect();
        let expected = [
            ("POST", "/items/i/tags", "tag"),
            ("DELETE", "/items/i/tags/a", "untag"),
            ("PUT", "/items/i/tags", "replace"),
            (
                "PUT",
                "/items/i/extensions/app.cursor?read_revision=absent",
                "write",
            ),
            ("DELETE", "/items/i/extensions/app.cursor", "delete"),
        ]
        .map(|(method, path, key)| (method.to_string(), path.to_string(), Some(key.to_string())));
        assert_eq!(sent, expected);
    }

    #[test]
    fn attach_uploads_then_creates_the_file_item_then_the_edge_from_it() {
        let scratch = tempfile::Builder::new()
            .prefix("marfa-attach-")
            .tempdir()
            .unwrap();
        let dir = scratch.path();
        let file = dir.join("avatar.png");
        std::fs::write(&file, b"png bytes").unwrap();
        let door = Door::open(vec![
            Answer::json(
                "201 Created",
                r#"{"hash":"sha256:h","mime_type":"image/png","size_bytes":9}"#,
            ),
            Answer::json(
                "201 Created",
                r#"{"item":{"id":"f1","type":"core.file.image"}}"#,
            ),
            Answer::json("201 Created", r#"{"edge":{"id":"e1"}}"#),
        ]);
        items::run(
            items::ItemsCommand::Attach(items::AttachArgs {
                id: "target".into(),
                file,
                mime_type: None,
                title: None,
                type_: None,
                if_duplicate: IfDuplicate::Add,
            }),
            &remote_at(&door),
            &QUIET,
        )
        .unwrap();
        let received = door.received();
        assert_eq!(received[0].method(), "POST");
        assert_eq!(received[0].path(), "/blobs");
        assert_eq!(received[0].header("content-type"), Some("image/png"));
        assert_eq!(received[0].body, "png bytes");
        let item: serde_json::Value = serde_json::from_str(&received[1].body).unwrap();
        assert_eq!(received[1].path(), "/items");
        assert_eq!(item["type"], "core.file.image");
        assert_eq!(item["properties"]["blob_ref"], "sha256:h");
        let edge: serde_json::Value = serde_json::from_str(&received[2].body).unwrap();
        assert_eq!(received[2].path(), "/edges");
        assert_eq!(edge["from_id"], "f1");
        assert_eq!(edge["to_id"], "target");
        assert_eq!(edge["edge_type"], "attached-to");
    }

    const HELD: &str = r#"{"data":[{"hash":"sha256:227dae38658f29c3a8494e65302e70b406162c2f581845339dfa19cbfad839d4","items":[{"id":"old","type":"core.file","title":"Novel"}],"more":false}]}"#;

    fn added_in(
        mode: IfDuplicate,
        answers: Vec<Answer>,
    ) -> (Vec<crate::door::Received>, Result<(), CliError>) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("novel.epub");
        std::fs::write(&file, b"epub bytes").unwrap();
        let door = Door::open(answers);
        let ran = items::run(
            items::ItemsCommand::Add(items::AddArgs {
                file,
                if_duplicate: mode,
                ..Default::default()
            }),
            &remote_at(&door),
            &QUIET,
        );
        (door.received(), ran)
    }

    fn lookup_answer(body: &str) -> Answer {
        Answer::json("200 OK", body)
    }

    fn upload_and_item() -> Vec<Answer> {
        vec![
            Answer::json(
                "201 Created",
                r#"{"hash":"sha256:227dae38658f29c3a8494e65302e70b406162c2f581845339dfa19cbfad839d4","mime_type":"application/epub+zip","size_bytes":10}"#,
            ),
            Answer::json("201 Created", r#"{"item":{"id":"f1","type":"core.file"}}"#),
        ]
    }

    #[test]
    fn a_file_is_hashed_whole_and_looked_up_before_its_upload() {
        let none = r#"{"data":[{"hash":"sha256:227dae38658f29c3a8494e65302e70b406162c2f581845339dfa19cbfad839d4","items":[],"more":false}]}"#;
        let mut answers = vec![lookup_answer(none)];
        answers.extend(upload_and_item());
        let (received, ran) = added_in(IfDuplicate::Ask, answers);
        ran.unwrap();
        assert_eq!(received.len(), 3);
        assert_eq!(received[0].path(), "/items/blobs");
        let asked: serde_json::Value = serde_json::from_str(&received[0].body).unwrap();
        let hash = asked["hashes"][0].as_str().unwrap();
        assert_eq!(asked["hashes"].as_array().unwrap().len(), 1);
        assert_eq!(hash.len(), "sha256:".len() + 64);
        assert_eq!(received[1].path(), "/blobs");
    }

    #[test]
    fn a_match_with_no_terminal_adds() {
        let mut answers = vec![lookup_answer(HELD)];
        answers.extend(upload_and_item());
        let (received, ran) = added_in(IfDuplicate::Ask, answers);
        ran.unwrap();
        assert_eq!(received.len(), 3);
        assert_eq!(received[2].path(), "/items");
    }

    #[test]
    fn skip_adds_nothing_when_an_item_holds_the_file_and_adds_when_none_does() {
        let (received, ran) = added_in(IfDuplicate::Skip, vec![lookup_answer(HELD)]);
        ran.unwrap();
        assert_eq!(
            received.len(),
            1,
            "a skipped file sent more than its lookup"
        );
        let none = r#"{"data":[{"hash":"sha256:227dae38658f29c3a8494e65302e70b406162c2f581845339dfa19cbfad839d4","items":[],"more":false}]}"#;
        let mut answers = vec![lookup_answer(none)];
        answers.extend(upload_and_item());
        let (received, ran) = added_in(IfDuplicate::Skip, answers);
        ran.unwrap();
        assert_eq!(received.len(), 3);
    }

    #[test]
    fn a_lookup_that_fails_never_stops_the_add() {
        for failing in [
            Answer::json(
                "404 Not Found",
                r#"{"error":{"code":"not_found","message":"no"}}"#,
            ),
            Answer::json(
                "405 Method Not Allowed",
                r#"{"error":{"code":"method_not_allowed","message":"no"}}"#,
            ),
            Answer::json(
                "403 Forbidden",
                r#"{"error":{"code":"type_not_permitted","message":"no"}}"#,
            ),
            Answer::json("200 OK", r#"{"unexpected":true}"#),
            Answer::hung_up(),
        ] {
            let mut answers = vec![failing];
            answers.extend(upload_and_item());
            let (received, ran) = added_in(IfDuplicate::Skip, answers);
            ran.unwrap();
            assert!(
                received.iter().any(|request| request.path() == "/items"),
                "the add did not go ahead"
            );
        }
    }

    #[test]
    fn an_unreadable_file_fails_before_any_request() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("novel.epub");
        std::fs::write(&file, b"epub bytes").unwrap();
        let witness = Door::open(upload_and_item());
        items::run(
            items::ItemsCommand::Add(items::AddArgs {
                file,
                if_duplicate: IfDuplicate::Add,
                ..Default::default()
            }),
            &remote_at(&witness),
            &QUIET,
        )
        .unwrap();
        assert!(
            witness
                .received()
                .iter()
                .any(|request| request.path() == "/blobs"),
            "a readable file's upload was not recorded"
        );

        let missing = PathBuf::from("/nonexistent/marfa-dup/none.epub");
        let door = Door::open(vec![Answer::json("200 OK", r#"{"ok":true}"#)]);
        let ran = items::run(
            items::ItemsCommand::Add(items::AddArgs {
                file: missing,
                ..Default::default()
            }),
            &remote_at(&door),
            &QUIET,
        );
        assert!(matches!(ran, Err(CliError::Io(_))), "{ran:?}");
        let _ = remote_at(&door).json(&Request::get(&["health"]));
        let received = door.received();
        assert_eq!(received.len(), 1, "the missing file sent a request");
        assert_eq!(received[0].path(), "/health");

        let folder = dir.path().join("a-directory");
        std::fs::create_dir(&folder).unwrap();
        let door = Door::open(vec![Answer::json("200 OK", r#"{"ok":true}"#)]);
        let ran = items::run(
            items::ItemsCommand::Add(items::AddArgs {
                file: folder,
                if_duplicate: IfDuplicate::Add,
                ..Default::default()
            }),
            &remote_at(&door),
            &QUIET,
        );
        let message = ran.expect_err("a directory was added").to_string();
        assert!(message.contains("a-directory"), "{message}");
        let _ = remote_at(&door).json(&Request::get(&["health"]));
        let received = door.received();
        assert_eq!(received.len(), 1, "the directory sent a request");
        assert_eq!(received[0].path(), "/health");
    }

    #[test]
    fn add_uploads_then_creates_the_file_item_and_links_nothing() {
        let scratch = tempfile::Builder::new()
            .prefix("marfa-add-")
            .tempdir()
            .unwrap();
        let dir = scratch.path();
        let file = dir.join("novel.epub");
        std::fs::write(&file, b"epub bytes").unwrap();
        let door = Door::open(vec![
            Answer::json(
                "201 Created",
                r#"{"hash":"sha256:h","mime_type":"application/epub+zip","size_bytes":10}"#,
            ),
            Answer::json("201 Created", r#"{"item":{"id":"f1","type":"core.file"}}"#),
        ]);
        items::run(
            items::ItemsCommand::Add(items::AddArgs {
                file,
                tags: vec!["reading".into()],
                if_duplicate: IfDuplicate::Add,
                ..Default::default()
            }),
            &remote_at(&door),
            &QUIET,
        )
        .unwrap();
        let received = door.received();
        assert_eq!(
            received.len(),
            2,
            "a file added on its own sent more than its upload and its item"
        );
        assert_eq!(received[0].path(), "/blobs");
        assert_eq!(
            received[0].header("content-type"),
            Some("application/epub+zip")
        );
        assert_eq!(received[0].body, "epub bytes");
        let item: serde_json::Value = serde_json::from_str(&received[1].body).unwrap();
        assert_eq!(received[1].path(), "/items");
        assert_eq!(item["type"], "core.file");
        assert_eq!(item["properties"]["blob_ref"], "sha256:h");
        assert_eq!(item["properties"]["title"], "novel.epub");
        assert_eq!(item["tags"], json!(["reading"]));
    }
}

#[test]
fn the_key_doors_send_the_selector_they_were_given() {
    let by_link = items::lookup_request(
        "t",
        &["v".to_string()],
        None,
        &[],
        &[],
        &["edges".to_string()],
    );
    assert_eq!(by_link.method, Method::Post);
    assert_eq!(by_link.path(), "/items/lookup");
    assert_eq!(
        body(&by_link),
        &json!({ "type": "t", "links": ["v"], "include": ["edges"] })
    );
    let by_key = items::lookup_request("t", &[], Some("s"), &["k".to_string()], &[], &[]);
    assert_eq!(
        body(&by_key),
        &json!({ "type": "t", "source": "s", "source_ids": ["k"] })
    );
    let moved =
        items::tombstones_request("t", &["v".to_string()], None, &[], "2026-01-01T00:00:00Z");
    assert_eq!(moved.method, Method::Post);
    assert_eq!(moved.path(), "/items/tombstones");
    assert_eq!(
        body(&moved),
        &json!({ "type": "t", "links": ["v"], "settled_at": "2026-01-01T00:00:00Z" })
    );
}

#[test]
fn connector_state_can_publish_and_clear_current_problems() {
    let problems =
        connectors::state_put_request("c1", "p1", json!({}), Some(r#"{"feed":"Unavailable"}"#))
            .unwrap();
    assert_eq!(
        problems.body,
        Body::Json(json!({"process":"p1","state":{},"problems":{"feed":"Unavailable"}}))
    );
    let clear = connectors::state_put_request("c1", "p1", json!({}), Some("{}")).unwrap();
    assert_eq!(
        clear.body,
        Body::Json(json!({"process":"p1","state":{},"problems":{}}))
    );
    assert!(connectors::state_put_request("c1", "p1", json!({}), Some(r#"{"feed":3}"#)).is_err());
}

#[test]
fn summaries_send_only_name_type_and_page_filters() {
    let request = items::summaries_request(
        Some("core.note"),
        Some("first line"),
        &PageArgs {
            all: false,
            limit: Some(2),
            cursor: Some("next".into()),
        },
    );
    assert_eq!(request.method, Method::Get);
    assert_eq!(request.path(), "/items/summaries");
    assert_eq!(
        request.query,
        vec![
            ("type".into(), "core.note".into()),
            ("q".into(), "first line".into()),
            ("limit".into(), "2".into()),
            ("cursor".into(), "next".into())
        ]
    );
}

#[test]
fn a_bin_listing_sends_the_items_it_names_as_one_list() {
    let sent = |ids: &[&str]| {
        items::bin_request(&items::BinCommand::List {
            type_: None,
            ids: ids.iter().map(|id| id.to_string()).collect(),
            query: None,
            page: PageArgs::default(),
        })
        .unwrap()
        .query
    };
    assert_eq!(sent(&["a", "b"]), vec![("ids".into(), "a,b".into())]);
    assert_eq!(sent(&[]), vec![]);
}

#[test]
fn an_avatar_is_put_to_its_door_as_the_file_itself() {
    let scratch = tempfile::Builder::new()
        .prefix("marfa-avatar-")
        .tempdir()
        .unwrap();
    let dir = scratch.path();
    let file = dir.join("me.png");
    std::fs::write(&file, b"avatar bytes").unwrap();
    let request = profile::avatar_request(&file).unwrap();
    assert_eq!(request.method, Method::Put);
    assert_eq!(request.path(), "/profile/avatar");
    assert_eq!(
        request.body,
        Body::File {
            path: file.clone(),
            content_type: "application/octet-stream".into()
        }
    );
}

#[test]
fn an_avatar_that_cannot_be_read_is_refused_before_any_request_is_built() {
    let missing = std::env::temp_dir().join(format!("marfa-no-avatar-{}.png", std::process::id()));
    match profile::avatar_request(&missing) {
        Err(CliError::Invalid(message)) => assert!(message.contains("cannot read"), "{message}"),
        other => panic!(
            "expected a refusal, got {:?}",
            other.map(|request| request.path())
        ),
    }
}

#[test]
fn an_avatar_path_that_is_a_directory_is_refused_before_any_request_is_built() {
    let scratch = tempfile::Builder::new()
        .prefix("marfa-avatar-dir-")
        .tempdir()
        .unwrap();
    let dir = scratch.path();
    let result = profile::avatar_request(dir);
    match result {
        Err(CliError::Invalid(message)) => {
            assert_eq!(
                message,
                format!("cannot read {}: not a file", dir.display())
            )
        }
        other => panic!("expected a refusal, got {:?}", other.map(|r| r.path())),
    }
}

#[test]
fn an_avatar_over_two_mebibytes_is_refused_before_any_request_is_built() {
    let scratch = tempfile::Builder::new()
        .prefix("marfa-avatar-big-")
        .tempdir()
        .unwrap();
    let dir = scratch.path();
    let file = dir.join("big.png");
    let limit = 2 * 1024 * 1024;
    // A sparse file: the size is what the check reads, not the bytes.
    let handle = std::fs::File::create(&file).unwrap();
    handle.set_len(limit + 1).unwrap();
    let over = profile::avatar_request(&file);
    handle.set_len(limit).unwrap();
    let exact = profile::avatar_request(&file);
    match over {
        Err(CliError::Invalid(message)) => assert_eq!(
            message,
            format!(
                "{} is over 2 MiB; use an avatar of 2 MiB or less",
                file.display()
            )
        ),
        other => panic!("expected a refusal, got {:?}", other.map(|r| r.path())),
    }
    assert!(exact.is_ok(), "an avatar of exactly 2 MiB is allowed");
}

#[test]
fn the_overview_is_one_credentialed_read_of_the_overview_path() {
    let request = overview::request();
    assert_eq!(request.method, Method::Get);
    assert_eq!(request.path(), "/overview");
    assert!(request.query.is_empty());
}

#[test]
fn the_overview_reads_as_sections_with_what_was_cut() {
    let text = overview::describe(&json!({
        "instance": { "name": "Marfa", "version": "0.1.2" },
        "credential": {
            "kind": "key",
            "label": "Notes agent",
            "type_permissions": { "write": ["core.note"], "read": ["*"] },
            "permissions": ["audit.read"]
        },
        "types": [{ "id": "core.note", "description": "Writing.", "count": 3 }],
        "total": 3,
        "edge_types": [
            { "id": "parent-of", "reverse_name": "child-of", "access": "read", "count": 1 },
            { "id": "references", "access": "write" }
        ],
        "tags": [{ "tag": "work", "count": 2 }],
        "views": [{ "id": "v1", "title": "Reading list" }],
        "truncated": { "tags": 40, "credential.type_permissions.read": 31 }
    }));
    assert_eq!(
        text,
        [
            "instance Marfa (0.1.2)",
            "credential key Notes agent",
            "  can read and write core.note",
            "  can read * (and others, 31 in all)",
            "  permissions audit.read",
            "",
            "types, 3 items in all",
            "  core.note (3)  Writing.",
            "",
            "edge types",
            "  parent-of (read, 1 edge, reversed child-of)",
            "  references (write)",
            "",
            "tags",
            "  work (2)",
            "  and 39 more, 40 in all",
            "",
            "views",
            "  v1  Reading list",
        ]
        .join("\n")
    );
}

#[test]
fn an_overview_of_a_credential_that_reaches_nothing_is_two_lines() {
    let text = overview::describe(&json!({
        "instance": { "name": "Marfa", "version": "abc" },
        "credential": { "kind": "app" }
    }));
    assert_eq!(text, "instance Marfa (abc)\ncredential app");
}

#[derive(clap::Parser)]
struct ListProbe {
    #[command(flatten)]
    args: items::ListArgs,
}

#[derive(clap::Parser)]
struct SearchProbe {
    #[command(flatten)]
    args: search::SearchArgs,
}

#[derive(clap::Parser)]
struct ExportProbe {
    #[command(flatten)]
    args: export::ExportArgs,
}

fn states_sent(door: &str, flags: &[&str]) -> Result<Option<String>, CliError> {
    use clap::Parser;
    let argv = ["marfa"].into_iter().chain(flags.iter().copied());
    let request = match door {
        "items list" => items::list_request(&ListProbe::try_parse_from(argv).unwrap().args),
        "search" => {
            let argv = argv.chain(["words"]);
            search::request(&SearchProbe::try_parse_from(argv).unwrap().args)
        }
        "export" => export::request(&ExportProbe::try_parse_from(argv).unwrap().args),
        other => panic!("no listing door {other}"),
    }?;
    Ok(query(&request, "state"))
}

#[test]
fn a_state_list_is_sent_as_the_servers_comma_separated_list() {
    for door in ["items list", "search", "export"] {
        let flags = &["--state", "active", "--state", "archived"];
        assert_eq!(
            states_sent(door, flags).unwrap().as_deref(),
            Some("active,archived"),
            "{door} {flags:?}"
        );
        // The witness for the absences below: one state and none are producible.
        assert_eq!(
            states_sent(door, &["--state", "any"]).unwrap().as_deref(),
            Some("any"),
            "{door}"
        );
        // An archive carries the bin unless told otherwise; the other doors leave it to the server.
        let unset = (door == "export").then_some("any");
        assert_eq!(states_sent(door, &[]).unwrap().as_deref(), unset, "{door}");
    }
    assert!(
        <ExportProbe as clap::Parser>::try_parse_from(["marfa", "--format", "ndjson"]).is_err()
    );
}

#[test]
fn a_comma_list_of_states_is_refused_where_each_state_is_a_repeat() {
    use clap::Parser;
    // The witness: the repeated form parses.
    assert!(
        ListProbe::try_parse_from(["marfa", "--state", "active", "--state", "archived"]).is_ok()
    );
    assert!(ListProbe::try_parse_from(["marfa", "--state", "active,archived"]).is_err());
}

#[test]
fn any_beside_another_state_is_refused_before_a_request() {
    for door in ["items list", "search", "export"] {
        for flags in [
            &["--state", "archived", "--state", "any"][..],
            &["--state", "active", "--state", "any"],
        ] {
            assert!(
                matches!(states_sent(door, flags), Err(CliError::Usage(_))),
                "{door} {flags:?} was let through"
            );
        }
    }
}

#[test]
fn a_key_minted_through_the_socket_must_name_its_access() {
    let named = |args: keys::KeyCreateArgs| keys::create_request(&args, true);
    let bare = || keys::KeyCreateArgs {
        label: "bare".into(),
        source: "bare-1".into(),
        ..Default::default()
    };
    let refused = named(bare()).unwrap_err();
    assert!(
        matches!(refused, crate::error::CliError::Usage(_)),
        "{refused}"
    );
    for flag in [
        "--permission",
        "--type-permission",
        "--no-permissions",
        "--all-access",
        "--claim",
    ] {
        assert!(refused.to_string().contains(flag), "{flag}: {refused}");
    }
    // The witness: the same mint sent to a server names nothing and is sent.
    let remote = keys::create_request(&bare(), false).unwrap();
    assert_eq!(
        body(&remote),
        &json!({ "label": "bare", "source": "bare-1" })
    );
    assert!(
        named(keys::KeyCreateArgs {
            default_tier: Some(Tier::Feed),
            ..bare()
        })
        .is_err()
    );
    let held = named(keys::KeyCreateArgs {
        maps: keys::PermissionMapArgs {
            type_permissions: vec!["core.note=read".into()],
            ..Default::default()
        },
        ..bare()
    })
    .unwrap();
    assert_eq!(
        body(&held)["type_permissions"],
        json!({ "core.note": "read" })
    );
    let claims = named(keys::KeyCreateArgs {
        claims: keys::ClaimArgs {
            claims: vec!["notes".into()],
            no_claims: false,
        },
        ..bare()
    })
    .unwrap();
    assert_eq!(body(&claims)["sources"], json!(["notes"]));
    let nothing = named(keys::KeyCreateArgs {
        no_permissions: true,
        ..bare()
    })
    .unwrap();
    assert_eq!(body(&nothing)["permissions"], json!([]));
}

#[test]
fn all_access_names_every_permission_and_every_map_at_its_widest() {
    use clap::ValueEnum;
    for local in [true, false] {
        let request = keys::create_request(
            &keys::KeyCreateArgs {
                label: "all".into(),
                source: "all-1".into(),
                all_access: true,
                ..Default::default()
            },
            local,
        )
        .unwrap();
        let sent = body(&request);
        let permissions: Vec<&str> = sent["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|permission| permission.as_str().unwrap())
            .collect();
        assert_eq!(permissions.len(), keys::Permission::value_variants().len());
        assert_eq!(permissions.len(), 14);
        assert_eq!(
            sent["type_permissions"],
            json!({ "*": "write", "app.*": "write" })
        );
        for map in [
            "extension_permissions",
            "edge_permissions",
            "metadata_permissions",
            "profile_permissions",
        ] {
            assert_eq!(sent[map], json!({ "*": "write" }), "{map}");
        }
        assert_eq!(sent.get("sources"), None);
    }
}
