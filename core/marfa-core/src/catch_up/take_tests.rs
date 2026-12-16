use super::take::{apply, unexplained};
use super::test_support::*;
use super::*;
use crate::model::Tier;
use crate::scripted::{Answer, Scripted, Then, event};
use crate::wire::EventPayload;

#[test]
fn an_image_already_read_again_for_does_not_hide_the_next() {
    images_read_again_for("user.photo");
}

#[test]
fn an_image_in_a_slice_of_every_type_is_read_again_for_as_in_a_named_one() {
    images_read_again_for(store::EVERY_TYPE);
}

fn images_read_again_for(declared: &str) {
    let dir = tempfile::tempdir().unwrap();
    let conn = store::open(&dir.path().join("core.sqlite")).unwrap();
    let mut photo = store::testing::wire_type("user.photo", None, Some("title"));
    photo.rest.insert(
        "fields".into(),
        serde_json::json!({ "cover": { "type": "thumbnail" } }),
    );
    store::replace_types(&conn, &[photo]).unwrap();
    let catalog = crate::catalog::load(&conn).unwrap();
    let slice = Slice {
        types: vec![declared.into()],
        tier: SliceTier::Library,
        whole: Vec::new(),
        query: None,
    };
    let event = |r#type: &str| {
        let image = "data:image/png;base64,iVBORw0KGgo=";
        serde_json::from_str::<EventPayload>(
            &serde_json::json!({
                "event_type": "item.created",
                "item": {
                    "id": "row", "type": r#type, "state": "active", "tier": "library",
                    "version": 1, "schema_version": 1, "source": "test",
                    "occurred_at": "2026-01-01T00:00:00Z",
                    "created_at": "2026-01-01T00:00:00Z",
                    "updated_at": "2026-01-01T00:00:00Z", "last_activity_at": "2026-01-01T00:00:00Z",
                    "properties": { "icon": image, "cover": image, "badge": image, "title": image },
                },
                "metadata": { "tags": [] },
            })
            .to_string(),
        )
        .unwrap()
    };
    let named = |property: &str| ("user.photo".to_string(), Some(property.to_string()));
    let mut refreshed = HashSet::new();
    let photo = event("user.photo");
    let mut met = Vec::new();
    while let Some(next) = unexplained(&catalog, &slice, "item.created", &photo, &refreshed, false)
    {
        met.push(next.clone());
        refreshed.insert(next);
    }
    assert_eq!(
        met,
        [named("icon"), named("badge"), named("title")],
        "an image read again for hid the next, or the thumbnail was named as one the catalog cannot explain"
    );

    let gone = event("user.gone");
    let unknown = ("user.gone".to_string(), None);
    assert_eq!(
        unexplained(&catalog, &slice, "item.created", &gone, &refreshed, false),
        Some(unknown.clone())
    );
    refreshed.insert(unknown);
    assert_eq!(
        unexplained(&catalog, &slice, "item.created", &gone, &refreshed, false),
        None
    );
}

#[test]
fn an_image_in_a_subtypes_text_field_named_like_the_parents_thumbnail_is_read_again_for() {
    let dir = tempfile::tempdir().unwrap();
    let conn = store::open(&dir.path().join("core.sqlite")).unwrap();
    let mut photo = store::testing::wire_type("user.photo", None, Some("title"));
    photo.rest.insert(
        "fields".into(),
        serde_json::json!({ "cover": { "type": "thumbnail" } }),
    );
    let mut link = store::testing::wire_type("user.photo.link", Some("user.photo"), None);
    link.rest.insert(
        "fields".into(),
        serde_json::json!({ "cover": { "type": "string" } }),
    );
    store::replace_types(&conn, &[photo, link]).unwrap();
    let catalog = crate::catalog::load(&conn).unwrap();
    let slice = Slice {
        types: vec![store::EVERY_TYPE.into()],
        tier: SliceTier::Library,
        whole: Vec::new(),
        query: None,
    };
    let event = |r#type: &str| {
        serde_json::from_str::<EventPayload>(
            &serde_json::json!({
                "event_type": "item.created",
                "item": {
                    "id": "row", "type": r#type, "state": "active", "tier": "library",
                    "version": 1, "schema_version": 1, "source": "test",
                    "occurred_at": "2026-01-01T00:00:00Z",
                    "created_at": "2026-01-01T00:00:00Z",
                    "updated_at": "2026-01-01T00:00:00Z", "last_activity_at": "2026-01-01T00:00:00Z",
                    "properties": { "cover": "data:image/png;base64,iVBORw0KGgo=" },
                },
                "metadata": { "tags": [] },
            })
            .to_string(),
        )
        .unwrap()
    };
    let refreshed = HashSet::new();
    assert_eq!(
        unexplained(
            &catalog,
            &slice,
            "item.created",
            &event("user.photo"),
            &refreshed,
            false
        ),
        None,
        "the parent's own thumbnail was named as one the catalog cannot explain"
    );
    assert_eq!(
        unexplained(
            &catalog,
            &slice,
            "item.created",
            &event("user.photo.link"),
            &refreshed,
            false
        ),
        Some(("user.photo.link".to_string(), Some("cover".to_string()))),
        "a subtype's text field was excluded as the parent's thumbnail"
    );
}

#[test]
fn a_move_between_the_tiers_of_a_slice_of_both_keeps_the_row() {
    let dir = tempfile::tempdir().unwrap();
    let conn = store::open(&dir.path().join("core.sqlite")).unwrap();
    store::replace_types(
        &conn,
        &[store::testing::wire_type(NOTE, None, Some("title"))],
    )
    .unwrap();
    let catalog = crate::catalog::load(&conn).unwrap();
    let event = |version: i64, tier: &str| {
        serde_json::from_str::<EventPayload>(
            &serde_json::json!({
                "listed": true,
                "event_type": "item.updated",
                "item": {
                    "id": "row", "type": NOTE, "state": "active", "tier": tier,
                    "version": version, "schema_version": 1, "source": "test",
                    "occurred_at": "2026-01-01T00:00:00Z",
                    "created_at": "2026-01-01T00:00:00Z",
                    "updated_at": format!("2026-01-01T00:00:0{version}Z"), "last_activity_at": format!("2026-01-01T00:00:0{version}Z"),
                    "properties": { "title": "inbox" },
                },
                "metadata": { "tags": [] },
            })
            .to_string(),
        )
        .unwrap()
    };
    let held = |conn: &rusqlite::Connection| {
        store::items_by_ids(conn, &["row".to_string()])
            .unwrap()
            .pop()
            .map(|item| item.tier)
    };
    for (tier, at_feed, after_move) in [
        (
            SliceTier::All,
            Some(Some(Tier::Feed)),
            Some(Some(Tier::Library)),
        ),
        (SliceTier::Feed, Some(Some(Tier::Feed)), None),
        (SliceTier::Library, None, Some(Some(Tier::Library))),
    ] {
        let slice = Slice {
            types: vec![NOTE.into()],
            tier,
            whole: Vec::new(),
            query: None,
        };
        let tx = conn.unchecked_transaction().unwrap();
        apply(
            &tx,
            &catalog,
            &slice,
            "item.created",
            &event(1, "feed"),
            None,
            None,
        )
        .unwrap();
        assert_eq!(held(&tx), at_feed, "a slice at {tier} before the move");
        apply(
            &tx,
            &catalog,
            &slice,
            "item.updated",
            &event(2, "library"),
            None,
            None,
        )
        .unwrap();
        assert_eq!(held(&tx), after_move, "a slice at {tier} after the move");
        tx.rollback().unwrap();
    }
}

#[test]
fn a_stream_that_ends_forgets_what_it_was_read_again_for() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    let with_image = |id: &str, cursor: &str| {
        let payload = item_payload("item.created", id, NOTE, 1).replace(
            &format!(r#""properties":{{"title":"{id}"}}"#),
            &format!(
                r#""properties":{{"title":"{id}","icon":"data:image/png;base64,iVBORw0KGgo="}}"#
            ),
        );
        assert!(payload.contains("icon"), "the image was not written in");
        event(cursor, "item.created", &payload)
    };
    let first = with_image("n1", "11");
    let second = with_image("n2", "12");
    server.on(
        "/events",
        vec![
            stream(vec![first.clone()], held()),
            stream(vec![first], Then::End),
            stream(vec![second.clone()], held()),
            stream(vec![second], held()),
        ],
    );
    let (_dir, core) = hydrated(&server);
    let run = follow_on(&core, STILL, None);
    assert_eq!(run.change().item_id.as_deref(), Some("n1"));
    assert_eq!(run.change().item_id.as_deref(), Some("n2"));
    run.stop();
    let report = run.ended().unwrap();
    assert_eq!(
        server.seen("/types").len(),
        4,
        "a stream after one that ended did not read the catalog again for an image its property had met before"
    );
    assert_eq!(report.reconnects, 3);
    assert_eq!(
        run.waits(),
        [STILL.reconnect_first],
        "a reopen for an image waited as a stream that ended early does"
    );
}

fn system_events() -> Answer {
    stream(
        vec![
            event(
                "11",
                "item.created",
                &item_payload("item.created", "feed", "system.connection", 1),
            ),
            event(
                "12",
                "item.created",
                &item_payload("item.created", "pinned", "system.connection", 1),
            ),
            event(
                "13",
                "item.created",
                &item_payload("item.created", "note", NOTE, 1),
            ),
            stream_live(Some("13")),
        ],
        Then::End,
    )
}

#[test]
fn a_copy_of_every_type_takes_no_app_row() {
    let server = Scripted::start();
    server.on(
        "/types",
        vec![types(&[(NOTE, None), ("app.acme.setting", None)])],
    );
    let events = || {
        stream(
            vec![
                event(
                    "11",
                    "item.created",
                    &item_payload("item.created", "setting", "app.acme.setting", 1),
                ),
                event(
                    "12",
                    "item.created",
                    &item_payload("item.created", "note", NOTE, 1),
                ),
                stream_live(Some("12")),
            ],
            Then::End,
        )
    };
    server.on("/events", vec![events(), events()]);
    let (_dir, core) = hydrated(&server);
    store::meta_set(&core.conn().unwrap(), store::META_SLICE_TYPES, "[\"*\"]").unwrap();

    core.catch_up().unwrap();

    assert!(
        core.get("note").unwrap().is_some(),
        "the witness was dropped"
    );
    assert_eq!(
        core.get("setting").unwrap(),
        None,
        "a slice of every type took an app row"
    );
    assert_eq!(stored_cursor(&core).as_deref(), Some("12"));
}

#[test]
fn a_copy_naming_a_visible_type_takes_no_hidden_subtype_of_it() {
    let server = Scripted::start();
    server.on(
        "/types",
        vec![types(&[(NOTE, None), ("app.other.setting", Some(NOTE))])],
    );
    let events = || {
        stream(
            vec![
                event(
                    "11",
                    "item.created",
                    &item_payload("item.created", "setting", "app.other.setting", 1),
                ),
                event(
                    "12",
                    "item.created",
                    &item_payload("item.created", "note", NOTE, 1),
                ),
                stream_live(Some("12")),
            ],
            Then::End,
        )
    };
    server.on("/events", vec![events(), events()]);
    let (_dir, core) = hydrated(&server);

    core.catch_up().unwrap();

    assert!(
        core.get("note").unwrap().is_some(),
        "the witness was dropped"
    );
    assert_eq!(
        core.get("setting").unwrap(),
        None,
        "a copy naming a visible type took its hidden subtype"
    );
}

#[test]
fn a_copy_of_every_type_takes_no_system_row_that_is_not_pinned() {
    let server = Scripted::start();
    server.on(
        "/types",
        vec![types(&[(NOTE, None), ("system.connection", None)])],
    );
    server.on("/events", vec![system_events(), system_events()]);
    let (_dir, core) = hydrated(&server);
    store::meta_set(&core.conn().unwrap(), store::META_SLICE_TYPES, "[\"*\"]").unwrap();
    store::pin(&core.conn().unwrap(), "pinned").unwrap();

    core.catch_up().unwrap();

    assert!(core.get("note").unwrap().is_some());
    assert_eq!(
        core.get("feed").unwrap(),
        None,
        "a slice of every type took a system row"
    );
    assert!(
        core.get("pinned").unwrap().is_some(),
        "a pinned system row stopped taking its updates"
    );
    assert_eq!(stored_cursor(&core).as_deref(), Some("13"));
}

#[test]
fn a_copy_keeps_the_app_rows_it_held_before_they_were_hidden() {
    let server = Scripted::start();
    server.on(
        "/types",
        vec![types(&[(NOTE, None), ("app.acme.setting", None)])],
    );
    let events = || {
        stream(
            vec![
                event(
                    "11",
                    "item.updated",
                    &item_payload("item.updated", "quiet", "app.acme.setting", 2),
                ),
                event(
                    "12",
                    "item.updated",
                    &item_payload("item.updated", "edited", "app.acme.setting", 2),
                ),
                event(
                    "13",
                    "item.updated",
                    &item_payload("item.updated", "note", NOTE, 2),
                ),
                stream_live(Some("13")),
            ],
            Then::End,
        )
    };
    server.on("/events", vec![events(), events()]);
    let (_dir, core) = hydrated(&server);
    {
        let conn = core.conn().unwrap();
        store::meta_set(&conn, store::META_SLICE_TYPES, "[\"*\"]").unwrap();
        store::replace_catalog(
            &conn,
            &WireCatalog {
                types: vec![
                    store::testing::wire_type(NOTE, None, Some("title")),
                    store::testing::wire_type("app.acme.setting", None, Some("title")),
                ],
                edge_types: Vec::new(),
            },
        )
        .unwrap();
        let catalog = crate::catalog::load(&conn).unwrap();
        for (id, ty) in [
            ("quiet", "app.acme.setting"),
            ("edited", "app.acme.setting"),
            ("note", NOTE),
        ] {
            let row = store::testing::wire_item(
                id,
                ty,
                "active",
                "2026-01-01T00:00:00Z",
                serde_json::json!({ "title": id }),
            );
            store::put_server_item(&conn, &row, Some(&[]), &catalog).unwrap();
            reach::set_listed(&conn, id, true).unwrap();
        }
    }
    let mut properties = serde_json::Map::new();
    properties.insert("title".into(), "waiting".into());
    core.update_item(
        "edited",
        &crate::Edit {
            properties,
            base_version: Some(1),
            ..crate::Edit::default()
        },
    )
    .unwrap();
    store::unpin(&core.conn().unwrap(), "edited").unwrap();

    core.catch_up().unwrap();

    assert_eq!(core.get("note").unwrap().unwrap().version, 2);
    assert_eq!(
        core.get("quiet").unwrap().map(|row| row.version),
        Some(2),
        "a held app row left the copy or missed its update"
    );
    assert!(
        core.get("edited").unwrap().is_some(),
        "an app row with a queued edit left the copy"
    );
    assert_eq!(stored_cursor(&core).as_deref(), Some("13"));
}
