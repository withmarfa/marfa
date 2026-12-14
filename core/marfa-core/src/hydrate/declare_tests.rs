use serde_json::{Value, json};

use super::test_support::{at_head, hydrate, page_of};
use crate::scripted::{self, Scripted};
use crate::stop_tests::copy;
use crate::{CoreError, store};

fn declared(id: &str, definition: Value) -> (String, String) {
    let mut definition = definition;
    definition["id"] = json!(id);
    (id.to_string(), definition.to_string())
}

fn naming(types: &[&str]) -> Value {
    json!({"tables": {"links": {"columns": {"to": {"type": "item", "type_constraints": types}}}}})
}

fn order(rows: Vec<(String, String)>) -> crate::Result<Vec<String>> {
    Ok(super::declare::in_order_of_registration(rows)?
        .into_iter()
        .map(|(id, _)| id)
        .collect())
}

#[test]
fn a_type_is_registered_after_the_types_its_table_columns_name_and_its_parent() {
    assert_eq!(
        order(vec![
            declared("app.r.areferring", naming(&["app.r.zreferenced"])),
            declared("app.r.child", json!({"parent": "app.r.zreferenced"})),
            declared("app.r.zreferenced", json!({})),
            declared("app.r.outside", naming(&["core.note"])),
        ])
        .unwrap(),
        [
            "app.r.zreferenced",
            "app.r.areferring",
            "app.r.child",
            "app.r.outside"
        ]
    );
    // The witness: in the order they came, the first names the second.
    assert_eq!(
        super::declare::registration_needs(
            "app.r.areferring",
            &naming(&["app.r.zreferenced"]).to_string()
        ),
        ["app.r.zreferenced"]
    );
}

#[test]
fn a_type_whose_table_names_itself_waits_for_nothing() {
    assert_eq!(
        order(vec![
            declared("app.r.tree", naming(&["app.r.tree", "app.r.leaf"])),
            declared("app.r.leaf", json!({})),
        ])
        .unwrap(),
        ["app.r.leaf", "app.r.tree"]
    );
}

#[test]
fn held_types_go_after_their_parents_and_a_parent_loop_goes_last_in_declared_order() {
    let (ordered, looped) = super::declare::in_order_of_need(
        vec![
            declared("app.r.child", json!({"parent": "app.r.parent"})),
            declared("app.r.a", json!({"parent": "app.r.b"})),
            declared("app.r.own", json!({"parent": "app.r.own"})),
            declared("app.r.b", json!({"parent": "app.r.a"})),
            declared("app.r.parent", json!({})),
        ],
        super::declare::parent_need,
    );
    let ids = |rows: Vec<(String, String)>| rows.into_iter().map(|(id, _)| id).collect::<Vec<_>>();
    assert_eq!(ids(ordered), ["app.r.own", "app.r.parent", "app.r.child"]);
    assert_eq!(ids(looped), ["app.r.a", "app.r.b"]);
}

#[test]
fn types_that_need_each_other_are_refused_by_name_before_any_is_sent() {
    for (rows, ring) in [
        (
            vec![
                declared("app.r.alone", json!({})),
                declared("app.r.a", naming(&["app.r.b"])),
                declared("app.r.b", naming(&["app.r.a"])),
            ],
            "app.r.a -> app.r.b -> app.r.a",
        ),
        (
            vec![
                declared("app.r.a", json!({"parent": "app.r.b"})),
                declared("app.r.b", naming(&["app.r.c"])),
                declared("app.r.c", naming(&["app.r.a"])),
            ],
            "app.r.a -> app.r.b -> app.r.c -> app.r.a",
        ),
        (
            vec![
                declared("app.r.waits", json!({"parent": "app.r.p"})),
                declared("app.r.p", json!({"parent": "app.r.q"})),
                declared("app.r.q", json!({"parent": "app.r.p"})),
            ],
            "app.r.p -> app.r.q -> app.r.p",
        ),
    ] {
        match order(rows) {
            Err(crate::CoreError::Invalid(message)) => {
                assert!(message.contains(ring), "{message} does not name {ring}")
            }
            other => panic!("a cycle was answered {other:?}"),
        }
    }
}

#[test]
fn a_stored_declaration_naming_provenance_is_reported_refused_and_never_sent() {
    let server = Scripted::start();
    let core = copy(&server);
    let kept = json!({
        "id": "app.recipe.stored", "fields": {},
        "provenance": { "origin": "plugin", "plugin": { "name": "tickets", "version": "1" } }
    });
    let control = json!({ "id": "app.recipe.control", "fields": {} });
    {
        let conn = core.conn().unwrap();
        for definition in [&kept, &control] {
            store::declare_type(
                &conn,
                definition["id"].as_str().unwrap(),
                &definition.to_string(),
            )
            .unwrap();
        }
    }
    let hydrated = |registrations: usize| {
        let mut answers = vec![scripted::certified(scripted::types(&[("core.note", None)]))];
        answers.extend(
            (0..registrations).map(|_| scripted::certified(scripted::json(201, r#"{"type":{}}"#))),
        );
        answers.push(scripted::certified(scripted::types(&[("core.note", None)])));
        server.on("/types", answers);
        server.on("/items", vec![page_of(&[])]);
        at_head(&server);
        hydrate(&core).unwrap()
    };
    let sent = |naming: &str| {
        server
            .seen("/types")
            .into_iter()
            .filter(|seen| seen.method != "GET")
            .filter(|seen| String::from_utf8_lossy(&seen.body).contains(naming))
            .count()
    };

    let first = hydrated(1);

    assert_eq!(first.registered_types, ["app.recipe.control"]);
    let refused: Vec<_> = first
        .unregistered_types
        .iter()
        .map(|refused| (refused.id.as_str(), refused.code.as_str()))
        .collect();
    assert_eq!(refused, [("app.recipe.stored", "invalid")]);
    assert!(
        first.unregistered_types[0].message.contains("provenance"),
        "the refusal did not name the key: {}",
        first.unregistered_types[0].message
    );
    assert_eq!(sent("app.recipe.control"), 1);
    assert_eq!(sent("app.recipe.stored"), 0);
    assert!(
        server
            .paths()
            .iter()
            .all(|path| !path.contains("app.recipe.stored")),
        "the stored type was asked about"
    );
    assert_eq!(
        core.declared_types().unwrap().len(),
        2,
        "the refused declaration was left in the store as the app made it"
    );

    let second = hydrated(1);

    assert_eq!(second.unregistered_types.len(), 1);
    assert_eq!(second.unregistered_types[0].id, "app.recipe.stored");
    assert_eq!(sent("app.recipe.stored"), 0);

    core.declare_types(&[
        json!({ "id": "app.recipe.stored", "fields": {} }),
        control.clone(),
    ])
    .unwrap();

    let third = hydrated(2);

    assert_eq!(
        third.registered_types,
        ["app.recipe.control", "app.recipe.stored"]
    );
    assert!(third.unregistered_types.is_empty());
    assert_eq!(sent("app.recipe.stored"), 1);
}

fn posts(server: &Scripted) -> Vec<scripted::Seen> {
    server
        .seen("/types")
        .into_iter()
        .filter(|seen| seen.method == "POST")
        .collect()
}

fn declare_one(core: &crate::Core, id: &str) {
    core.declare_types(&[json!({ "id": id, "fields": {} })])
        .unwrap();
}

#[test]
fn an_ordinary_fill_registers_a_declared_type_and_names_the_confirmed_instance() {
    let server = Scripted::start();
    let core = copy(&server);
    declare_one(&core, "app.recipe.kept");
    server.on(
        "/types",
        vec![
            scripted::certified(scripted::types(&[("core.note", None)])),
            scripted::certified(scripted::json(201, r#"{"type":{}}"#)),
            scripted::certified(scripted::types(&[
                ("core.note", None),
                ("app.recipe.kept", None),
            ])),
        ],
    );
    server.on("/items", vec![page_of(&[])]);
    at_head(&server);

    let filled = hydrate(&core).unwrap();

    assert_eq!(filled.registered_types, ["app.recipe.kept"]);
    let sent = posts(&server);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].instance.as_deref(), Some(scripted::INSTANCE));
    assert!(
        server
            .seen("/events")
            .iter()
            .chain(server.seen("/items").iter())
            .chain(
                server
                    .seen("/types")
                    .iter()
                    .filter(|seen| seen.method == "GET"),
            )
            .all(|seen| seen.instance.is_none())
    );
}

#[test]
fn a_fill_registers_nothing_when_the_server_changes_instance_before_the_declaration() {
    let server = Scripted::start();
    let core = copy(&server);
    declare_one(&core, "app.recipe.moved");
    // An unnamed registration is taken, so a fill that omits the header registers on the new instance.
    server.on(
        "/types",
        vec![
            scripted::certified(scripted::types(&[("core.note", None)])),
            scripted::changed_instance(
                scripted::INSTANCE,
                scripted::certified(scripted::json(201, r#"{"type":{}}"#)),
            ),
            scripted::certified(scripted::types(&[
                ("core.note", None),
                ("app.recipe.moved", None),
            ])),
        ],
    );
    server.on("/items", vec![page_of(&[])]);
    at_head(&server);

    let refused = hydrate(&core).unwrap_err();

    match refused {
        CoreError::CopyExpired { reason, .. } => {
            assert_eq!(reason, crate::http::INSTANCE_CHANGED);
        }
        other => panic!("the new instance took the registration: {other:?}"),
    }
    let sent = posts(&server);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].instance.as_deref(), Some(scripted::INSTANCE));
    assert!(
        core.declared_types()
            .unwrap()
            .iter()
            .any(|row| { row.get("id").and_then(|id| id.as_str()) == Some("app.recipe.moved") })
    );
}
