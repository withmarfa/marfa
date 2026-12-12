use super::*;
use crate::test_support::{object, parsed, text};

#[test]
fn a_copy_that_never_reached_a_server_holds_the_types_marfa_ships() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite").display().to_string();
    let core = Core::open(path, None, None, None).unwrap();
    assert_eq!(core.status().unwrap().catalog_version, None);
    assert!(
        core.item_types()
            .unwrap()
            .iter()
            .any(|held| held.id == "core.note")
    );
    assert_eq!(core.edge_type("parent-of".into()).unwrap().id, "parent-of");
}

#[test]
fn names_and_previews_items_in_order_and_refuses_a_key_that_repeats() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite").display().to_string();
    let core = Core::open(path, None, None, None).unwrap();
    let item = |r#type: &str, properties: JsonObject| ItemDisplayInput {
        r#type: r#type.into(),
        properties,
        id: None,
    };
    let shown = core
        .item_displays(vec![
            item(
                "core.note",
                object(serde_json::json!({ "body": "Groceries\n- **milk**" })),
            ),
            item("acme.unknown", object(serde_json::json!({}))),
        ])
        .unwrap();
    assert_eq!(
        shown,
        vec![
            ItemDisplay {
                name: Some("Groceries".into()),
                preview: Some("milk".into()),
            },
            ItemDisplay {
                name: None,
                preview: None,
            },
        ]
    );
    let repeated = JsonObject {
        members: ["body", "body"]
            .map(|key| JsonMember {
                key: key.into(),
                value: JsonValue::Null,
            })
            .into(),
    };
    assert!(matches!(
        core.item_displays(vec![item("core.note", repeated)]),
        Err(MarfaError::Invalid { .. })
    ));
}

#[test]
fn an_edge_type_crosses_with_its_reverse_name_and_the_end_that_writes_it() {
    let mut held = marfa_core::EdgeType {
        id: "mentor-of".into(),
        label: "Mentees".into(),
        reverse_label: "Mentors".into(),
        description: None,
        cardinality: "one-to-many".into(),
        reverse_name: Some("mentored-by".into()),
        written_from: marfa_core::WrittenFrom::To,
        from_type_constraints: vec!["*".into()],
        to_type_constraints: vec!["*".into()],
        cascade_on_delete: "orphan".into(),
        properties: vec![marfa_core::TypeField {
            name: "since".into(),
            r#type: "string".into(),
            required: false,
            label: "Since".into(),
            description: None,
            declared_by: "mentor-of".into(),
            definition: serde_json::json!({ "type": "string" }),
        }],
        shipped: false,
        acyclic: false,
        flat: false,
    };
    let crossed = EdgeType::from(held.clone());
    assert_eq!(crossed.reverse_name.as_deref(), Some("mentored-by"));
    assert_eq!(crossed.label, "Mentees");
    assert_eq!(crossed.reverse_label, "Mentors");
    assert_eq!(crossed.written_from, EdgeWrittenFrom::To);
    assert_eq!(
        text(&crossed.properties[0].definition),
        r#"{"type":"string"}"#
    );
    held.written_from = marfa_core::WrittenFrom::From;
    assert_eq!(
        EdgeType::from(held.clone()).written_from,
        EdgeWrittenFrom::From
    );
    held.written_from = marfa_core::WrittenFrom::None;
    assert_eq!(EdgeType::from(held).written_from, EdgeWrittenFrom::None);
}

#[test]
fn a_copy_declares_types_and_hands_them_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite").display().to_string();
    let core = Core::open(path, None, None, None).unwrap();
    core.declare_types(vec![parsed(
        r#"{"id":"app.recipe.entry","fields":{"title":{"type":"string","required":true},"author":{"type":"string"}}}"#,
    )])
    .unwrap();
    let names: Vec<String> = core
        .item_type("app.recipe.entry".into())
        .unwrap()
        .fields
        .into_iter()
        .map(|field| field.name)
        .collect();
    assert_eq!(names, ["title", "author"]);
    let held = core.declared_types().unwrap();
    assert_eq!(held.len(), 1);
    assert!(text(&held[0]).contains("app.recipe.entry"));
    assert!(matches!(
        core.declare_types(vec![JsonObject {
            members: vec![JsonMember {
                key: "id".into(),
                value: JsonValue::Number(f64::INFINITY),
            }],
        }]),
        Err(MarfaError::Invalid { .. })
    ));
}
