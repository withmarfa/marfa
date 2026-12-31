use super::*;

#[test]
fn an_edit_records_what_it_read_only_on_the_version_held() {
    let conn = store::testing::conn();
    let mut row = store::testing::note("row", "title", "held", "2026-01-01T00:00:00Z");
    row.version = 5;
    store::upsert_item(
        &conn,
        &row,
        None,
        &marfa_rules::catalog::Indexing::default(),
    )
    .unwrap();
    store::replace_types(
        &conn,
        &[store::testing::wire_type("core.note", None, Some("title"))],
    )
    .unwrap();
    let catalog = crate::catalog::load(&conn).unwrap();
    let edit = |base| Edit {
        properties: serde_json::json!({ "body": "edited", "notes": "new" })
            .as_object()
            .unwrap()
            .clone(),
        base_version: Some(base),
        source_id: None,
        ..Edit::default()
    };
    let held = queue_update(&conn, &catalog, "row", &edit(5), &[], Based::OnHeld).unwrap();
    let read: Value =
        serde_json::from_str(&store::read_of(&conn, &held.id).unwrap().unwrap()).unwrap();
    assert_eq!(
        read,
        serde_json::json!({ "type": "core.note", "properties": { "body": "held", "notes": null } })
    );
    let earlier = queue_update(&conn, &catalog, "row", &edit(3), &[], Based::AsRead).unwrap();
    assert_eq!(store::read_of(&conn, &earlier.id).unwrap(), None);
}

fn clearing_copy() -> Core {
    let core = held_copy();
    let mut row = store::testing::wire_item(
        "row",
        "core.note",
        "active",
        "2026-01-01T00:00:00Z",
        serde_json::json!({
            "title": "server",
            "body": "body",
            "notes": "to clear",
            "courier": { "nested": ["undeclared", 1] },
        }),
    );
    row.version = 3;
    store::put_server_item(
        &core.conn().unwrap(),
        &row,
        None,
        &marfa_rules::catalog::Catalog::empty(),
    )
    .unwrap();
    core
}

fn clear(base: i64, names: &[&str]) -> Edit {
    Edit {
        base_version: Some(base),
        clear_properties: names.iter().map(|name| (*name).to_string()).collect(),
        ..Edit::default()
    }
}

#[test]
fn a_clear_removes_only_the_properties_it_names_and_sends_them() {
    let core = clearing_copy();
    let queued = core
        .update_item("row", &clear(3, &["notes", "never-held"]))
        .unwrap();
    assert_eq!(
        core.get("row").unwrap().unwrap().properties,
        properties(serde_json::json!({
            "title": "server",
            "body": "body",
            "courier": { "nested": ["undeclared", 1] },
        }))
    );
    let queue = core.queue().unwrap();
    assert_eq!(queue.len(), 1);
    assert_eq!(
        queue[0].body,
        serde_json::json!({
            "properties": {},
            "version": 3,
            "clear_properties": ["notes", "never-held"],
        })
    );
    let read: Value = serde_json::from_str(
        &store::read_of(&core.conn().unwrap(), &queued.id)
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        read,
        serde_json::json!({ "type": "core.note", "properties": { "notes": "to clear", "never-held": null } })
    );
}

#[test]
fn a_clear_beside_a_set_lays_both_and_refuses_one_name_in_both() {
    let core = clearing_copy();
    let both = Edit {
        properties: properties(serde_json::json!({ "notes": "new" })),
        ..clear(3, &["notes"])
    };
    let before = core.get("row").unwrap();
    let Err(CoreError::Validation { code, message, .. }) = core.update_item("row", &both) else {
        panic!("a property both set and cleared was queued");
    };
    assert_eq!(code, "validation_error");
    assert!(message.contains("notes"), "{message}");
    assert_eq!(core.get("row").unwrap(), before);
    assert!(core.queue().unwrap().is_empty());

    assert!(matches!(
        core.update_item("row", &clear(3, &[""])),
        Err(CoreError::Validation { .. })
    ));
    assert!(core.queue().unwrap().is_empty());

    // The witness: setting one property and clearing another is queued.
    let apart = Edit {
        properties: properties(serde_json::json!({ "title": "mine" })),
        ..clear(3, &["notes"])
    };
    core.update_item("row", &apart).unwrap();
    let shown = core.get("row").unwrap().unwrap().properties;
    assert_eq!(shown.get("title"), Some(&Value::from("mine")));
    assert!(!shown.contains_key("notes"));
}

#[test]
fn a_clear_of_a_required_field_is_refused_on_the_held_and_an_earlier_version() {
    let core = validation_copy();
    let mut row = store::testing::wire_item(
        "typed",
        "acme.child",
        "active",
        "2026-01-01T00:00:00Z",
        serde_json::json!({ "title": "valid", "read": true }),
    );
    row.version = 3;
    store::put_server_item(
        &core.conn().unwrap(),
        &row,
        None,
        &marfa_rules::catalog::Catalog::empty(),
    )
    .unwrap();
    for (based, edit) in [
        (Based::OnHeld, clear(3, &["title"])),
        (Based::AsRead, clear(1, &["title"])),
    ] {
        let refused = match based {
            Based::OnHeld => core.update_item("typed", &edit),
            Based::AsRead => core.update_item_as_read("typed", &edit),
            Based::Exact => unreachable!("not among the cases"),
        };
        let Err(CoreError::Validation { code, .. }) = refused else {
            panic!("a clear of a required field was queued: {refused:?}");
        };
        assert_eq!(code, "invalid_properties");
        assert!(core.queue().unwrap().is_empty());
    }
    // The witness: an optional field clears.
    core.update_item("typed", &clear(3, &["read"])).unwrap();
    assert!(
        !core
            .get("typed")
            .unwrap()
            .unwrap()
            .properties
            .contains_key("read")
    );
}

#[test]
fn a_waiting_clear_stays_shown_over_a_newer_server_row_and_keeps_what_it_did_not_name() {
    let core = clearing_copy();
    core.update_item("row", &clear(3, &["notes"])).unwrap();
    let conn = core.conn().unwrap();
    let mut newer = store::testing::wire_item(
        "row",
        "core.note",
        "active",
        "2026-01-01T00:00:00Z",
        serde_json::json!({
            "title": "changed elsewhere",
            "body": "body",
            "notes": "to clear",
            "courier": { "nested": ["undeclared", 1] },
            "added": "since",
        }),
    );
    newer.version = 4;
    store::put_server_item(&conn, &newer, None, &marfa_rules::catalog::Catalog::empty()).unwrap();
    store::lay_waiting_writes_over(&conn, "row", &|_| marfa_rules::catalog::Indexing::default())
        .unwrap();
    drop(conn);
    assert_eq!(
        core.get("row").unwrap().unwrap().properties,
        properties(serde_json::json!({
            "title": "changed elsewhere",
            "body": "body",
            "courier": { "nested": ["undeclared", 1] },
            "added": "since",
        }))
    );
}

#[test]
fn a_moved_clear_drops_a_name_it_never_read_a_value_for() {
    let core = clearing_copy();
    let queued = core
        .update_item("row", &clear(3, &["notes", "never-held"]))
        .unwrap();
    let conn = core.conn().unwrap();
    store::move_edit(&conn, &queued.id, 5, None).unwrap();
    let body: Value = serde_json::from_str(&store::payload_of(&conn, &queued.id).unwrap()).unwrap();
    assert_eq!(body["version"], 5);
    assert_eq!(body["clear_properties"], serde_json::json!(["notes"]));
}

#[test]
fn a_create_with_state_location_and_edges_is_one_write_the_copy_already_shows() {
    let core = held_copy();
    let target = server_held_item(&core, "core.note", serde_json::json!({}));
    let draft = Draft {
        r#type: "core.note".into(),
        properties: serde_json::json!({ "title": "Pinned" })
            .as_object()
            .unwrap()
            .clone(),
        state: Some(ItemState::Archived),
        capture_latitude: Some(51.5),
        capture_longitude: Some(-0.25),
        edges: [("references".to_string(), vec![target.clone()])].into(),
        ..Default::default()
    };
    let queued = core.create_item(&draft).unwrap();
    let id = queued.item_id.clone().unwrap();
    let writes = core.queue().unwrap();
    assert_eq!(writes.len(), 1);
    let body: Value =
        serde_json::from_str(&store::payload_of(&core.conn().unwrap(), &queued.id).unwrap())
            .unwrap();
    assert_eq!(body["state"], "archived");
    assert_eq!(body["capture_latitude"], 51.5);
    assert_eq!(body["edges"], serde_json::json!({ "references": [target] }));
    let shown = core.get(&id).unwrap().unwrap();
    assert_eq!(shown.state, ItemState::Archived);
    assert_eq!(
        (shown.capture_latitude, shown.capture_longitude),
        (Some(51.5), Some(-0.25))
    );
    let edges = core.edges_from(&id).unwrap();
    assert_eq!(edges.len(), 1);
    assert_eq!(
        (edges[0].to_id.as_str(), edges[0].edge_type.as_str()),
        (target.as_str(), "references")
    );
}

#[test]
fn an_edit_sets_the_items_own_time_and_clearing_it_returns_the_creation_time() {
    let core = held_copy();
    let edit = |change: Edit| {
        let version = core.get("row").unwrap().unwrap().version;
        core.update_item(
            "row",
            &Edit {
                base_version: Some(version),
                ..change
            },
        )
    };
    edit(Edit {
        occurred_at: Some("2025-06-01T12:00:00Z".into()),
        ..Default::default()
    })
    .unwrap();
    let held = core.get("row").unwrap().unwrap();
    assert_eq!(held.occurred_at, "2025-06-01T12:00:00.000Z");
    edit(Edit {
        clear_occurred_at: true,
        ..Default::default()
    })
    .unwrap();
    let cleared = core.get("row").unwrap().unwrap();
    assert_eq!(cleared.occurred_at, "2026-01-01T00:00:00.000Z");
    assert!(matches!(
        edit(Edit {
            occurred_at: Some("2025-06-01T12:00:00Z".into()),
            clear_occurred_at: true,
            ..Default::default()
        }),
        Err(CoreError::Invalid(_))
    ));
}

#[test]
fn a_keyed_create_naming_no_tier_leaves_the_held_rows_tier_and_sends_none() {
    for slice in ["all", "feed"] {
        let core = held_copy();
        {
            let conn = core.conn().unwrap();
            store::meta_set(&conn, store::META_SLICE_TIER, slice).unwrap();
            let mut inbox = store::testing::note("inbox", "server", "body", "2026-01-01T00:00:00Z");
            inbox.tier = Some("feed".into());
            inbox.source = "reader".into();
            inbox.source_id = Some("article-1".into());
            store::put_server_item(
                &conn,
                &inbox,
                Some(&[]),
                &marfa_rules::catalog::Catalog::empty(),
            )
            .unwrap();
        }
        let keyed = |source_id: &str| Draft {
            r#type: "core.note".into(),
            properties: properties(serde_json::json!({ "title": "Synced", "body": "again" })),
            source: Some("reader".into()),
            source_id: Some(source_id.into()),
            ..Default::default()
        };
        let resynced = core.create_item(&keyed("article-1")).unwrap();
        // The witness: a key naming no held row is queued at the slice's tier, which the drain sends where a lookup finds no row.
        let fresh = core.create_item(&keyed("article-2")).unwrap();
        let again = core.create_item(&keyed("article-2")).unwrap();
        let shown = |write: &QueuedWrite| {
            core.get(write.item_id.as_deref().unwrap())
                .unwrap()
                .unwrap()
                .tier
        };
        assert_eq!(shown(&resynced), Some(Tier::Feed), "{slice}");
        let conn = core.conn().unwrap();
        let sent = |write: &QueuedWrite| {
            serde_json::from_str::<Value>(&store::payload_of(&conn, &write.id).unwrap())
                .unwrap()
                .get("tier")
                .cloned()
        };
        assert_eq!(
            sent(&resynced),
            None,
            "a resync from a slice at {slice} moved the row"
        );
        let slice_tier: SliceTier = slice.parse().unwrap();
        assert_eq!(
            sent(&fresh),
            Some(Value::String(slice_tier.create_tier().as_str().into())),
            "{slice}"
        );
        assert_eq!(sent(&again), sent(&fresh), "{slice}");
        assert!(!store::pinned(&conn, resynced.item_id.as_deref().unwrap()).unwrap());

        let resynced_id = resynced.item_id.clone().unwrap();
        store::clear_slice(&conn).unwrap();
        let mut inbox = store::testing::note("inbox", "server", "body", "2026-01-01T00:00:00Z");
        inbox.tier = Some("feed".into());
        inbox.source = "reader".into();
        inbox.source_id = Some("article-1".into());
        store::put_server_item(
            &conn,
            &inbox,
            Some(&[]),
            &marfa_rules::catalog::Catalog::empty(),
        )
        .unwrap();
        assert!(!store::item_held(&conn, &resynced_id).unwrap());
        let catalog = crate::catalog::load(&conn).unwrap();
        hydrate::lay_queue_over(&conn, &catalog, &[], None).unwrap();
        assert_eq!(
            store::items_by_ids(&conn, std::slice::from_ref(&resynced_id))
                .unwrap()
                .pop()
                .and_then(|item| item.tier),
            Some(Tier::Feed),
            "{slice}"
        );
    }
}

#[test]
fn a_create_naming_no_tier_takes_the_slices_and_library_in_a_slice_of_both() {
    for (slice, named, sent, pinned) in [
        ("all", None, Tier::Library, false),
        ("all", Some(Tier::Feed), Tier::Feed, false),
        ("feed", None, Tier::Feed, false),
        ("library", None, Tier::Library, false),
        // The witness that a create the slice does not hold is told apart.
        ("library", Some(Tier::Feed), Tier::Feed, true),
    ] {
        let core = held_copy();
        store::meta_set(&core.conn().unwrap(), store::META_SLICE_TIER, slice).unwrap();
        let queued = core
            .create_item(&Draft {
                r#type: "core.note".into(),
                properties: properties(serde_json::json!({ "title": "Inbox" })),
                tier: named,
                ..Default::default()
            })
            .unwrap();
        let id = queued.item_id.clone().unwrap();
        assert_eq!(
            core.get(&id).unwrap().unwrap().tier,
            Some(sent),
            "shown from a slice at {slice}"
        );
        let conn = core.conn().unwrap();
        let body: Value =
            serde_json::from_str(&store::payload_of(&conn, &queued.id).unwrap()).unwrap();
        assert_eq!(body["tier"], sent.as_str(), "sent from a slice at {slice}");
        assert_eq!(
            store::pinned(&conn, &id).unwrap(),
            pinned,
            "pinned from a slice at {slice}"
        );
    }
}

#[test]
fn the_note_of_a_trash_that_named_an_item_alone_ends_with_the_next_trash_or_restore() {
    let core = held_copy();
    let alone = |id: &str| store::trashed_alone(&core.conn().unwrap(), id).unwrap();
    // The witness: an ordinary delete notes nothing.
    core.delete_item("row").unwrap();
    assert!(!alone("row"));
    core.restore_item("row").unwrap();
    core.trash_named_item("row").unwrap();
    assert!(alone("row"));
    core.restore_item("row").unwrap();
    assert!(!alone("row"));
    core.trash_named_item("row").unwrap();
    core.restore_item("row").unwrap();
    core.delete_item("row").unwrap();
    assert!(!alone("row"));

    core.restore_item("row").unwrap();
    core.trash_named_item("row").unwrap();
    store::adopt_answered_id(&core.conn().unwrap(), "row", "answered").unwrap();
    assert!(
        alone("answered"),
        "the note stayed on the id the item left behind"
    );
}

#[test]
fn a_folder_s_edit_moved_onto_a_version_of_unknown_fingerprint_keeps_the_base_it_recorded() {
    let core = clearing_copy();
    store::meta_set(
        &core.conn().unwrap(),
        crate::folder::settings_file::META_FOLDER,
        "folder",
    )
    .unwrap();
    let queued = core.update_item("row", &clear(3, &["notes"])).unwrap();
    let conn = core.conn().unwrap();
    let recorded = store::base_fingerprint(&conn, &queued.id).unwrap();
    assert!(
        recorded.is_some(),
        "the edit recorded no fingerprint to keep"
    );

    store::move_edit(&conn, &queued.id, 5, None).unwrap();

    let row = store::queued_write(&conn, &queued.id).unwrap().unwrap();
    assert_eq!(
        (
            row.base_version,
            store::base_fingerprint(&conn, &queued.id).unwrap()
        ),
        (Some(3), recorded),
        "the edit went on a version it cannot prove, with no fingerprint"
    );
    let body: Value = serde_json::from_str(&store::payload_of(&conn, &queued.id).unwrap()).unwrap();
    assert_eq!(body["version"], 3);
}

#[test]
fn an_edit_moved_onto_the_version_an_answer_gave_names_that_answer_s_fingerprint() {
    let core = clearing_copy();
    let queued = core.update_item("row", &clear(3, &["notes"])).unwrap();
    let conn = core.conn().unwrap();

    store::move_edit_printed(&conn, &queued.id, 5, None, Some("1:the-answer-at-5")).unwrap();

    let row = store::queued_write(&conn, &queued.id).unwrap().unwrap();
    assert_eq!(row.base_version, Some(5));
    assert_eq!(
        store::base_fingerprint(&conn, &queued.id)
            .unwrap()
            .as_deref(),
        Some("1:the-answer-at-5")
    );
}

#[test]
fn a_folder_s_edit_moved_back_behind_a_refused_one_goes_on_its_base_though_no_fingerprint_is_known()
{
    let core = clearing_copy();
    store::meta_set(
        &core.conn().unwrap(),
        crate::folder::settings_file::META_FOLDER,
        "folder",
    )
    .unwrap();
    let queued = core.update_item("row", &clear(3, &["notes"])).unwrap();
    let conn = core.conn().unwrap();
    assert!(
        store::base_fingerprint(&conn, &queued.id)
            .unwrap()
            .is_some()
    );

    store::move_edit(&conn, &queued.id, 1, None).unwrap();

    let row = store::queued_write(&conn, &queued.id).unwrap().unwrap();
    assert_eq!(
        (
            row.base_version,
            store::base_fingerprint(&conn, &queued.id).unwrap()
        ),
        (Some(1), None),
        "an edit that read a refused one's fields stayed ahead of it"
    );
}

#[test]
fn a_save_drops_the_link_an_unanswered_save_drew_and_keeps_one_made_behind_both() {
    const FIRST: &str = "01a00000-0000-7000-8000-00000000000a";
    const SECOND: &str = "01a00000-0000-7000-8000-00000000000b";
    let core = held_copy();
    for id in ["saved", FIRST, SECOND] {
        let mut row = store::testing::note(id, id, "", "2026-01-01T00:00:00Z");
        row.source_id = Some(id.into());
        let catalog = marfa_rules::catalog::Catalog::empty();
        store::put_server_item(&core.conn().unwrap(), &row, None, &catalog).unwrap();
    }
    let save = |target: &str| {
        core.create_item(&Draft {
            r#type: "core.note".into(),
            properties: properties(serde_json::json!({ "title": "saved" })),
            source: Some("test".into()),
            source_id: Some("saved".into()),
            edges: std::collections::BTreeMap::from([("references".into(), vec![target.into()])]),
            ..Draft::default()
        })
        .unwrap()
    };
    save(FIRST);
    let second = save(SECOND);
    let linked = core
        .create_edge(&EdgeDraft {
            from_id: "saved".into(),
            to_id: FIRST.into(),
            edge_type: "references".into(),
            ..EdgeDraft::default()
        })
        .unwrap();
    let conn = core.conn().unwrap();
    let listed = |edge: &str| {
        let served = store::testing::wire_edge(edge, "saved", FIRST, "references");
        store::decide_edges(&conn, &second.id, &second.body, Some("test"), &[served])
            .unwrap()
            .unwrap()
            .edges
    };
    assert_eq!(
        listed("drawn by the first save"),
        serde_json::json!({ "references": [SECOND] })
    );
    assert_eq!(
        listed(&linked.edge_id.unwrap()),
        serde_json::json!({ "references": [SECOND, FIRST] })
    );
}

#[test]
fn a_removal_of_a_link_a_save_drew_goes_to_the_servers_link_unless_a_later_link_stands() {
    const TO: &str = "01a00000-0000-7000-8000-00000000000a";
    const ELSEWHERE: &str = "01a00000-0000-7000-8000-00000000000b";
    // An item holds one edge of this type, so the person can move one.
    const EDGE_TYPE: &str = "comments-on";
    #[derive(Debug, PartialEq)]
    enum Later {
        Made,
        Met,
        Unanswered,
        Parked,
        Unsent,
        Refused,
        Before,
    }
    #[derive(Debug)]
    enum Then {
        Stays,
        Removed,
        OtherRemoved,
        Moved,
        MovedBack,
        OtherTypeMoved,
    }
    for (later, then, overtaken) in [
        (Later::Made, Then::Stays, true),
        (Later::Met, Then::Stays, true),
        (Later::Unanswered, Then::Stays, true),
        (Later::Parked, Then::Stays, true),
        (Later::Met, Then::Removed, false),
        (Later::Met, Then::OtherRemoved, false),
        (Later::Met, Then::Moved, false),
        (Later::Met, Then::MovedBack, true),
        (Later::Met, Then::OtherTypeMoved, true),
        (Later::Unsent, Then::Stays, false),
        (Later::Refused, Then::Stays, false),
        (Later::Before, Then::Stays, false),
    ] {
        let case = format!("{later:?}, {then:?}");
        let core = held_copy();
        for id in ["saved", TO, ELSEWHERE] {
            let row = store::testing::note(id, id, "", "2026-01-01T00:00:00Z");
            let catalog = marfa_rules::catalog::Catalog::empty();
            store::put_server_item(&core.conn().unwrap(), &row, None, &catalog).unwrap();
        }
        let link = || {
            core.create_edge(&EdgeDraft {
                from_id: "saved".into(),
                to_id: TO.into(),
                edge_type: EDGE_TYPE.into(),
                ..EdgeDraft::default()
            })
            .unwrap()
        };
        let before = (later == Later::Before).then(link);
        core.create_item(&Draft {
            r#type: "core.note".into(),
            source_id: Some("key".into()),
            edges: std::collections::BTreeMap::from([(EDGE_TYPE.into(), vec![TO.into()])]),
            ..Draft::default()
        })
        .unwrap();
        let drawn = store::edges_to(&core.conn().unwrap(), TO)
            .unwrap()
            .into_iter()
            .find(|edge| edge.version == 0 && edge.from_id != "saved")
            .unwrap();
        let removal = core.delete_edge(&drawn.id).unwrap();
        let linked = before.unwrap_or_else(link);
        let linked_edge = linked.edge_id.clone().unwrap();
        if !matches!(later, Later::Made | Later::Unsent) {
            let conn = core.conn().unwrap();
            store::mark_sent(&conn, &linked.id).unwrap();
            let refused = |constraint: &str| {
                serde_json::json!({ "error": {
                    "code": "edge_constraint_violation", "details": { "constraint": constraint },
                } })
                .to_string()
            };
            let answer = match later {
                Later::Met | Later::Before => Some((Verdict::Refused, Some(refused("duplicate")))),
                Later::Refused => Some((Verdict::Refused, Some(refused("cardinality")))),
                Later::Parked => Some((Verdict::Blocked, None)),
                _ => None,
            };
            if let Some((verdict, answer)) = answer {
                store::record_verdict(
                    &conn,
                    &linked.id,
                    &store::Answered {
                        verdict,
                        reason: Some(if verdict == Verdict::Blocked {
                            "credential_refused"
                        } else {
                            "edge_constraint_violation"
                        }),
                        answer: answer.as_deref(),
                        conflicted_copy_id: None,
                    },
                )
                .unwrap();
            }
        }
        let moved = |edge: &str, to: &str, version| {
            core.update_edge(
                edge,
                &EdgeEdit {
                    to_id: Some(to.into()),
                    base_version: Some(version),
                    ..EdgeEdit::default()
                },
            )
            .unwrap();
        };
        match then {
            Then::Stays => {}
            Then::Removed => {
                core.delete_edge(&linked_edge).unwrap();
            }
            Then::OtherRemoved => {
                let theirs = store::testing::wire_edge("theirs", "saved", TO, EDGE_TYPE);
                store::take_server_edge(&core.conn().unwrap(), &theirs).unwrap();
                core.delete_edge("theirs").unwrap();
            }
            Then::Moved => moved(&linked_edge, ELSEWHERE, 0),
            Then::MovedBack => {
                moved(&linked_edge, ELSEWHERE, 0);
                moved(&linked_edge, TO, 0);
            }
            Then::OtherTypeMoved => {
                let other = store::testing::wire_edge("other", "saved", TO, "in-thread");
                store::take_server_edge(&core.conn().unwrap(), &other).unwrap();
                moved("other", ELSEWHERE, 1);
            }
        }
        let served = if later == Later::Made {
            linked_edge.as_str()
        } else {
            "the save's"
        };
        let conn = core.conn().unwrap();
        // The save lands on the item the later link leads from.
        store::adopt_answered_id(&conn, &drawn.from_id, "saved").unwrap();
        let edge = store::testing::wire_edge(served, "saved", TO, EDGE_TYPE);
        store::take_server_edge(&conn, &edge).unwrap();

        let removal = store::queued_write(&conn, &removal.id).unwrap().unwrap();
        assert_eq!(
            (removal.verdict, removal.edge_id.as_deref() == Some(served)),
            if overtaken {
                (Some(Verdict::Accepted), false)
            } else {
                (None, true)
            },
            "{case}"
        );
        assert_eq!(
            store::edges_from(&conn, "saved")
                .unwrap()
                .iter()
                .any(|edge| edge.id == served),
            overtaken,
            "{case}"
        );
        assert!(
            store::restored::removal_receipts(&conn).unwrap().is_empty(),
            "{case}"
        );
    }
}

#[test]
fn a_clearing_keeps_a_link_and_its_removal_while_a_save_refused_unsent_can_be_judged_by_them() {
    const TO: &str = "01a00000-0000-7000-8000-00000000000a";
    const OTHER: &str = "01a00000-0000-7000-8000-00000000000b";
    let core = held_copy();
    for id in ["saved", TO, OTHER] {
        let mut row = store::testing::note(id, id, "", "2026-01-01T00:00:00Z");
        row.source_id = Some(id.into());
        let catalog = marfa_rules::catalog::Catalog::empty();
        store::put_server_item(&core.conn().unwrap(), &row, None, &catalog).unwrap();
    }
    let link = || {
        core.create_edge(&EdgeDraft {
            from_id: "saved".into(),
            to_id: TO.into(),
            edge_type: "references".into(),
            ..EdgeDraft::default()
        })
        .unwrap()
    };
    let first = link();
    let save = core
        .create_item(&Draft {
            r#type: "core.note".into(),
            properties: properties(serde_json::json!({ "title": "saved" })),
            source: Some("test".into()),
            source_id: Some("saved".into()),
            edges: std::collections::BTreeMap::from([("references".into(), vec![OTHER.into()])]),
            ..Draft::default()
        })
        .unwrap();
    let removal = core.delete_edge(first.edge_id.as_deref().unwrap()).unwrap();
    let later = link();
    let removed_again = core.delete_edge(later.edge_id.as_deref().unwrap()).unwrap();
    let conn = core.conn().unwrap();
    let answered = |id: &str, verdict| {
        store::record_verdict(
            &conn,
            id,
            &store::Answered {
                verdict,
                reason: None,
                answer: None,
                conflicted_copy_id: None,
            },
        )
        .unwrap();
    };
    let kept = [&save.id, &removal.id, &later.id, &removed_again.id].map(String::clone);
    for id in [&first.id].into_iter().chain(&kept[1..]) {
        store::mark_sent(&conn, id).unwrap();
        answered(id, Verdict::Accepted);
    }
    // Refused without being sent, so a release can still send it.
    answered(&save.id, Verdict::Refused);
    let ids = || -> Vec<String> {
        store::queued_writes(&conn)
            .unwrap()
            .into_iter()
            .map(|write| write.id)
            .collect()
    };

    store::forget_answered(&conn).unwrap();
    assert_eq!(ids(), kept);

    answered(&save.id, Verdict::Accepted);
    store::forget_answered(&conn).unwrap();
    assert!(ids().is_empty(), "the witness: {:?}", ids());
}

#[test]
fn a_clearing_takes_a_link_made_behind_a_save_the_server_refused_for_good() {
    const TO: &str = "01a00000-0000-7000-8000-00000000000a";
    let core = held_copy();
    for id in ["other", TO] {
        let row = store::testing::note(id, id, "", "2026-01-01T00:00:00Z");
        let catalog = marfa_rules::catalog::Catalog::empty();
        store::put_server_item(&core.conn().unwrap(), &row, None, &catalog).unwrap();
    }
    let save = core
        .create_item(&Draft {
            r#type: "core.note".into(),
            edges: std::collections::BTreeMap::from([("references".into(), vec![TO.into()])]),
            ..Draft::default()
        })
        .unwrap();
    let drawn = store::edges_to(&core.conn().unwrap(), TO)
        .unwrap()
        .remove(0);
    let removal = core.delete_edge(&drawn.id).unwrap();
    let later = core
        .create_edge(&EdgeDraft {
            from_id: "other".into(),
            to_id: TO.into(),
            edge_type: "references".into(),
            ..EdgeDraft::default()
        })
        .unwrap();
    let conn = core.conn().unwrap();
    let answered = |id: &str, verdict| {
        store::record_verdict(
            &conn,
            id,
            &store::Answered {
                verdict,
                reason: None,
                answer: None,
                conflicted_copy_id: None,
            },
        )
        .unwrap();
    };
    let held = || store::queued_write(&conn, &later.id).unwrap().is_some();
    for id in [&later.id, &save.id] {
        store::mark_sent(&conn, id).unwrap();
    }
    answered(&later.id, Verdict::Accepted);
    store::forget_answered(&conn).unwrap();
    assert!(held(), "the save can still make the link the removal is of");

    answered(&save.id, Verdict::Refused);
    // Its create refused, the removal can never be sent.
    answered(&removal.id, Verdict::Refused);
    store::forget_answered(&conn).unwrap();
    assert!(!held());
}
