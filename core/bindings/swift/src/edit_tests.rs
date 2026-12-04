use super::*;
use crate::test_support::{copy_with_entries, draft, entries, parsed, text};

fn edit(properties_json: &str, base_version: i64) -> Edit {
    Edit {
        occurred_at: None,
        clear_occurred_at: false,
        properties: parsed(properties_json),
        replace_properties: false,
        clear_properties: Vec::new(),
        base_version,
        source_id: None,
        r#type: None,
        tier: None,
        exact: false,
    }
}

#[test]
fn an_edit_crosses_with_its_move_and_its_whole_properties() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite").display().to_string();
    let core = Core::open(path, None, None, None).unwrap();
    let note = core
        .create_item(draft(
            "core.note",
            r#"{"body":"b","title":"t","notes":"n"}"#,
        ))
        .unwrap()
        .item_id
        .unwrap();
    let body =
        |write: &QueuedWrite| serde_json::Value::Object(write.body.clone().into_map().unwrap());

    let merged = core
        .update_item(note.clone(), edit(r#"{"title":"T"}"#, 0))
        .unwrap();
    assert_eq!(body(&merged).get("properties_mode"), None);
    let held = core.get(note.clone()).unwrap().unwrap();
    assert_eq!(
        text(&held.properties),
        r#"{"body":"b","title":"T","notes":"n"}"#
    );

    let replaced = core
        .update_item(
            note.clone(),
            Edit {
                occurred_at: None,
                clear_occurred_at: false,
                replace_properties: true,
                ..edit(r#"{"body":"b2"}"#, 0)
            },
        )
        .unwrap();
    assert_eq!(body(&replaced)["properties_mode"], "replace");
    assert_eq!(
        text(&core.get(note.clone()).unwrap().unwrap().properties),
        r#"{"body":"b2"}"#,
        "a whole edit left the properties it did not name"
    );

    let moved = core
        .update_item(
            note.clone(),
            Edit {
                occurred_at: None,
                clear_occurred_at: false,
                r#type: Some("core.task".into()),
                tier: Some(Tier::Feed),
                ..edit(r#"{"title":"a task"}"#, 0)
            },
        )
        .unwrap();
    assert_eq!(
        (
            &body(&moved)["type"],
            &body(&moved)["retype"],
            &body(&moved)["tier"]
        ),
        (
            &serde_json::json!("core.task"),
            &serde_json::json!(true),
            &serde_json::json!("feed")
        )
    );
    let held = core.get(note.clone()).unwrap().unwrap();
    assert_eq!(
        (held.r#type.as_str(), held.tier),
        ("core.task", Some(Tier::Feed))
    );

    let queued = core.queue().unwrap().len();
    assert!(matches!(
        core.update_item(
            note.clone(),
            Edit {
                occurred_at: None,
                clear_occurred_at: false,
                r#type: Some("acme.nothing".into()),
                ..edit("{}", 0)
            },
        ),
        Err(MarfaError::UnknownType { .. })
    ));
    assert_eq!(
        core.queue().unwrap().len(),
        queued,
        "a retype to a type the catalog does not hold was queued"
    );
    assert_eq!(core.get(note).unwrap().unwrap().r#type, "core.task");
}

#[test]
fn an_edge_edit_crosses_with_the_one_end_it_moves() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite").display().to_string();
    let core = Core::open(path, None, None, None).unwrap();
    let note = |title: &str| {
        core.create_item(draft(
            "core.note",
            &format!(r#"{{"body":"b","title":"{title}"}}"#),
        ))
        .unwrap()
        .item_id
        .unwrap()
    };
    let (first, second, third, child) =
        (note("first"), note("second"), note("third"), note("child"));
    let edge = core
        .create_edge(EdgeDraft {
            from_id: first.clone(),
            to_id: child.clone(),
            edge_type: "parent-of".into(),
            properties: JsonObject::default(),
            id: None,
        })
        .unwrap()
        .edge_id
        .unwrap();
    let move_to = |end: EdgeEnd, to: &str| EdgeEdit {
        properties: JsonObject::default(),
        base_version: 0,
        moves: Some(EdgeMove { end, to: to.into() }),
    };

    let moved = core
        .update_edge(edge.clone(), move_to(EdgeEnd::From, &second))
        .unwrap()
        .expect("a move of an end was not queued");
    let body = serde_json::Value::Object(moved.body.clone().into_map().unwrap());
    assert_eq!(body["from_id"], serde_json::json!(second));
    assert_eq!(body.get("to_id"), None);
    let parents: Vec<String> = core
        .edges_to(child.clone())
        .unwrap()
        .into_iter()
        .map(|edge| edge.from_id)
        .collect();
    assert_eq!(parents, vec![second.clone()]);
    assert!(core.edges_from(first.clone()).unwrap().is_empty());

    let queued = core.queue().unwrap().len();
    assert!(
        core.update_edge(edge.clone(), move_to(EdgeEnd::From, &second))
            .unwrap()
            .is_none(),
        "a move to the source the edge holds was queued"
    );
    assert_eq!(core.queue().unwrap().len(), queued);
    for (end, to, code) in [
        (EdgeEnd::From, child.as_str(), "edge_cycle"),
        (EdgeEnd::To, first.as_str(), "validation_error"),
    ] {
        match core.update_edge(edge.clone(), move_to(end, to)) {
            Err(MarfaError::Validation { code: refused, .. }) => assert_eq!(refused, code),
            other => panic!("a move the server refuses was answered {other:?}"),
        }
        let moves = EdgeMove { end, to: to.into() };
        match core.check_edge_move(edge.clone(), moves) {
            Err(MarfaError::Validation { code: refused, .. }) => assert_eq!(refused, code),
            other => panic!("the check of a move the server refuses was answered {other:?}"),
        }
    }
    let parent = |source: &str| EdgeDraft {
        from_id: source.into(),
        to_id: child.clone(),
        edge_type: "parent-of".into(),
        properties: JsonObject::default(),
        id: None,
    };
    for (source, details) in [
        (
            &second,
            serde_json::json!({
                "edge_type": "parent-of",
                "from_id": second,
                "to_id": child,
                "constraint": "duplicate",
            }),
        ),
        (
            &third,
            serde_json::json!({
                "edge_type": "parent-of",
                "to_id": child,
                "constraint": "cardinality",
            }),
        ),
    ] {
        match core.check_edge(parent(source)) {
            Err(MarfaError::Validation {
                code,
                details: Some(carried),
                ..
            }) => {
                assert_eq!(code, "edge_constraint_violation");
                assert_eq!(carried, JsonValue::from(details));
            }
            other => panic!("a second parent was answered {other:?}"),
        }
    }
    for to in [&second, &third] {
        core.check_edge_move(
            edge.clone(),
            EdgeMove {
                end: EdgeEnd::From,
                to: to.clone(),
            },
        )
        .expect("the check refused a move the update takes");
    }
    assert_eq!(core.queue().unwrap().len(), queued);
}

#[test]
fn a_value_nested_past_what_the_server_reads_is_refused_invalid_whole() {
    let (_dir, _path, core) = copy_with_entries();
    let nested = |arrays: usize| {
        let deep = (0..arrays).fold(JsonValue::Null, |inner, _| JsonValue::Array(vec![inner]));
        JsonObject {
            members: vec![JsonMember {
                key: "deep".into(),
                value: deep,
            }],
        }
    };
    let id = core
        .create_item(draft("app.test.entry", r#"{"title":"t"}"#))
        .unwrap()
        .item_id
        .unwrap();
    let version = core.get(id.clone()).unwrap().unwrap().version;
    let queued = core.queue().unwrap().len();
    // The properties object and 63 arrays pass the binding's own limit,
    // and the body that holds them is one level too deep for the core.
    for arrays in [62 + 1, 62 + 2, 200] {
        let created = core.create_item(Draft {
            state: None,
            capture_latitude: None,
            capture_longitude: None,
            edges: HashMap::new(),
            properties: nested(arrays),
            ..draft("app.test.entry", "{}")
        });
        let updated = core.update_item(
            id.clone(),
            Edit {
                occurred_at: None,
                clear_occurred_at: false,
                properties: nested(arrays),
                ..edit("{}", version)
            },
        );
        for refusal in [created.map(|_| ()), updated.map(|_| ())] {
            assert!(
                matches!(refusal, Err(MarfaError::Invalid { .. })),
                "{arrays}: {refusal:?}"
            );
        }
    }
    assert_eq!(core.queue().unwrap().len(), queued);
    core.create_item(Draft {
        state: None,
        capture_latitude: None,
        capture_longitude: None,
        edges: HashMap::new(),
        properties: nested(62),
        ..draft("app.test.entry", "{}")
    })
    .unwrap();
    assert_eq!(core.queue().unwrap().len(), queued + 1);
}

#[test]
fn properties_of_every_json_kind_cross_in_and_out_unchanged() {
    let (_dir, _path, core) = copy_with_entries();
    let properties = r#"{
            "title": "caf\u00e9 \ud83d\ude00 \u2028 \n \"quoted\"",
            "nothing": null, "yes": true, "no": false,
            "small": -7, "beyond": 1152921504606847000, "least": -1152921504606847000,
            "ratio": 0.1, "whole": 2.0, "tiny": 1e-300,
            "list": [1, [2, [3, {"deep": [null, "x"]}]]], "empty": {}, "none": [],
            "z": 1, "a": 2, "10": 3, "2": 4
        }"#;
    let id = core
        .create_item(draft("app.test.entry", properties))
        .unwrap()
        .item_id
        .unwrap();
    let held = core.get(id.clone()).unwrap().unwrap();
    assert_eq!(held.unreadable_properties, None);
    // The copy writes a number as the server does, so a whole float is an
    // integer, and keeps the keys in the order they were written.
    let wanted = parsed(
        r#"{
            "title": "caf\u00e9 \ud83d\ude00 \u2028 \n \"quoted\"",
            "nothing": null, "yes": true, "no": false,
            "small": -7, "beyond": 1152921504606847000, "least": -1152921504606847000,
            "ratio": 0.1, "whole": 2, "tiny": 1e-300,
            "list": [1, [2, [3, {"deep": [null, "x"]}]]], "empty": {}, "none": [],
            "z": 1, "a": 2, "10": 3, "2": 4
        }"#,
    );
    assert_eq!(held.properties, wanted);
    let member = |name: &str| {
        held.properties
            .members
            .iter()
            .find(|m| m.key == name)
            .map(|m| m.value.clone())
    };
    assert_eq!(
        member("beyond"),
        Some(JsonValue::Integer(1_152_921_504_606_847_000))
    );
    assert_eq!(
        member("least"),
        Some(JsonValue::Integer(-1_152_921_504_606_847_000))
    );
    assert_eq!(member("ratio"), Some(JsonValue::Number(0.1)));
    assert_eq!(member("whole"), Some(JsonValue::Integer(2)));
    assert_eq!(member("nothing"), Some(JsonValue::Null));
    let listed = core
        .list(
            entries(),
            Some(Sort {
                field: Some(SortField::CreatedAt),
                direction: Some(SortDirection::Ascending),
            }),
        )
        .unwrap()
        .items();
    assert_eq!(listed[0].properties, wanted);
    // An integer the server would serve back with other digits is refused.
    for value in ["9007199254740993", "-9223372036854775808"] {
        let refused = core.create_item(draft(
            "app.test.entry",
            &format!(r#"{{"beyond": {value}}}"#),
        ));
        assert!(
            matches!(refused, Err(MarfaError::Validation { .. })),
            "{value}: {refused:?}"
        );
    }
}

#[test]
fn a_draft_and_an_edit_that_name_no_properties_cross_as_an_empty_object() {
    let (_dir, _path, core) = copy_with_entries();
    let id = core
        .create_item(Draft {
            state: None,
            capture_latitude: None,
            capture_longitude: None,
            edges: HashMap::new(),
            properties: JsonObject::default(),
            ..draft("app.test.entry", "{}")
        })
        .unwrap()
        .item_id
        .unwrap();
    let held = core.get(id.clone()).unwrap().unwrap();
    assert!(held.properties.members.is_empty());
    assert_eq!(held.unreadable_properties, None);
    let write = core
        .update_item(
            id,
            Edit {
                occurred_at: None,
                clear_occurred_at: false,
                tier: Some(Tier::Feed),
                ..edit("{}", held.version)
            },
        )
        .unwrap();
    let sent = write.body.members.iter().find(|m| m.key == "properties");
    assert_eq!(
        sent.map(|m| &m.value),
        Some(&JsonValue::Object(JsonObject::default()))
    );
}

#[test]
fn an_edit_keeps_every_property_it_does_not_name_including_ones_the_type_does_not_declare() {
    let (_dir, _path, core) = copy_with_entries();
    let id = core
        .create_item(draft(
            "app.test.entry",
            r#"{"title":"t","unknown":{"nested":[1,2.5,"x"]},"also":null}"#,
        ))
        .unwrap()
        .item_id
        .unwrap();
    let version = core.get(id.clone()).unwrap().unwrap().version;
    core.update_item(id.clone(), edit(r#"{"title":"T"}"#, version))
        .unwrap();
    assert_eq!(
        text(&core.get(id.clone()).unwrap().unwrap().properties),
        r#"{"title":"T","unknown":{"nested":[1,2.5,"x"]},"also":null}"#
    );
    // A clear removes what it names and no other.
    let version = core.get(id.clone()).unwrap().unwrap().version;
    let cleared = core
        .update_item(
            id.clone(),
            Edit {
                clear_properties: vec!["also".into()],
                ..edit("{}", version)
            },
        )
        .unwrap();
    assert_eq!(
        text(&core.get(id.clone()).unwrap().unwrap().properties),
        r#"{"title":"T","unknown":{"nested":[1,2.5,"x"]}}"#
    );
    let sent = cleared
        .body
        .members
        .iter()
        .find(|m| m.key == "clear_properties");
    assert_eq!(
        sent.map(|m| &m.value),
        Some(&JsonValue::Array(vec![JsonValue::String("also".into())]))
    );
    // A whole edit clears what it leaves out, which is its meaning.
    core.update_item(
        id.clone(),
        Edit {
            occurred_at: None,
            clear_occurred_at: false,
            replace_properties: true,
            ..edit(r#"{"title":"U"}"#, version)
        },
    )
    .unwrap();
    assert_eq!(
        text(&core.get(id).unwrap().unwrap().properties),
        r#"{"title":"U"}"#
    );
}

#[test]
fn an_exact_edit_asks_the_server_to_refuse_it_where_the_item_has_moved() {
    let (_dir, _path, core) = copy_with_entries();
    for exact in [false, true] {
        let id = core
            .create_item(draft("app.test.entry", r#"{"title":"t"}"#))
            .unwrap()
            .item_id
            .unwrap();
        let version = core.get(id.clone()).unwrap().unwrap().version;
        let queued = core
            .update_item(
                id,
                Edit {
                    exact,
                    ..edit(r#"{"title":"T"}"#, version)
                },
            )
            .unwrap();
        let named = queued
            .body
            .members
            .iter()
            .find(|m| m.key == "version_match")
            .map(|m| &m.value);
        assert_eq!(
            named,
            exact.then(|| JsonValue::String("exact".into())).as_ref(),
            "exact {exact}"
        );
    }
}

#[test]
fn a_value_the_core_cannot_hold_is_refused_before_anything_is_queued() {
    let (_dir, _path, core) = copy_with_entries();
    let id = core
        .create_item(draft("app.test.entry", r#"{"title":"t"}"#))
        .unwrap()
        .item_id
        .unwrap();
    let version = core.get(id.clone()).unwrap().unwrap().version;
    let queued = core.queue().unwrap().len();
    let member = |key: &str, value: JsonValue| JsonObject {
        members: vec![JsonMember {
            key: key.into(),
            value,
        }],
    };
    let twice = JsonObject {
        members: vec![
            JsonMember {
                key: "a".into(),
                value: JsonValue::Null,
            },
            JsonMember {
                key: "a".into(),
                value: JsonValue::Bool(true),
            },
        ],
    };
    for bad in [
        member("rating", JsonValue::Number(f64::NAN)),
        member(
            "rating",
            JsonValue::Array(vec![JsonValue::Number(f64::INFINITY)]),
        ),
        twice,
    ] {
        let created = core.create_item(Draft {
            state: None,
            capture_latitude: None,
            capture_longitude: None,
            edges: HashMap::new(),
            properties: bad.clone(),
            ..draft("app.test.entry", "{}")
        });
        let updated = core.update_item(
            id.clone(),
            Edit {
                occurred_at: None,
                clear_occurred_at: false,
                properties: bad.clone(),
                ..edit("{}", version)
            },
        );
        let extension = core.write_extension(id.clone(), "acme.x".into(), bad.clone(), None);
        for refusal in [
            created.map(|_| ()),
            updated.map(|_| ()),
            extension.map(|_| ()),
        ] {
            assert!(
                matches!(refusal, Err(MarfaError::Invalid { .. })),
                "{bad:?}"
            );
        }
    }
    assert_eq!(core.queue().unwrap().len(), queued);
}
