use serde_json::Value;

use super::*;
use crate::drain::settle::Landed;
use crate::drain::unshown::Base;
use crate::model::{Draft, Edit};
use crate::wire::WireItem;

const NOTE: &str = "core.note";
const EVENT: &str = "core.event";

fn copy() -> Core {
    let core = Core::open_in_memory(None).unwrap();
    let conn = core.conn().unwrap();
    let types = [(NOTE, "body"), (EVENT, "description")].map(|(id, text)| {
        let mut declared = store::testing::wire_type(id, None, Some("title"));
        let fields = json!({ "title": { "type": "string" }, text: { "type": "string" } });
        declared.rest.insert("fields".into(), fields);
        declared
    });
    store::replace_types(&conn, &types).unwrap();
    store::upsert_item(&conn, &now(NOTE, 1, "title"), None, &Default::default()).unwrap();
    drop(conn);
    core
}

fn now(r#type: &str, version: i64, title: &str) -> WireItem {
    let mut item = store::testing::note("mine", title, "body", "2026-01-01T00:00:00Z");
    item.r#type = r#type.into();
    item.version = version;
    item
}

fn sets(properties: Value) -> Edit {
    Edit {
        properties: properties.as_object().unwrap().clone(),
        base_version: Some(1),
        ..Default::default()
    }
}

fn to_event() -> Edit {
    Edit {
        r#type: Some(EVENT.into()),
        base_version: Some(1),
        ..Default::default()
    }
}

fn queue(core: &Core, edit: Edit) -> QueuedWrite {
    core.update_item("mine", &edit).unwrap()
}

fn answered(core: &Core, ahead: &QueuedWrite, item: &WireItem) {
    let conn = core.conn().unwrap();
    conn.execute(
        "UPDATE queue SET verdict = 'accepted', sent = 1 WHERE id = ?1",
        [&ahead.id],
    )
    .unwrap();
    let ahead = store::queued_write(&conn, &ahead.id).unwrap().unwrap();
    let at = AnsweredAt {
        version: item.version,
        item: Some(item),
        made: None,
        print: None,
        landed: None,
    };
    move_edits_behind(&conn, &ahead, Verdict::Accepted, false, "mine", &at).unwrap();
}

fn base(core: &Core, edit: &QueuedWrite) -> Option<i64> {
    let conn = core.conn().unwrap();
    store::queued_write(&conn, &edit.id)
        .unwrap()
        .unwrap()
        .base_version
}

#[test]
fn text_waits_on_its_own_base_where_the_item_was_moved_to_a_type_without_its_field() {
    let whole = Edit {
        replace_properties: true,
        ..sets(json!({ "title": "mine", "body": "late" }))
    };
    let cleared = Edit {
        clear_properties: vec!["body".into()],
        ..sets(json!({}))
    };
    for (text, held_back) in [
        (sets(json!({ "body": "late" })), 1),
        (whole, 1),
        (cleared, 3),
    ] {
        for (r#type, version, expected) in [(EVENT, 3, held_back), (NOTE, 2, 2)] {
            let core = copy();
            let title = queue(&core, sets(json!({ "title": "mine" })));
            let text = queue(&core, text.clone());
            answered(&core, &title, &now(r#type, version, "mine"));
            assert_eq!(base(&core, &text), Some(expected), "{type}: {}", text.body);
        }
    }
}

#[test]
fn text_moved_onto_one_answer_is_still_held_back_from_a_later_one_of_another_type() {
    let core = copy();
    let first = queue(&core, sets(json!({ "title": "mine" })));
    let second = queue(&core, sets(json!({ "title": "mine again" })));
    let text = queue(
        &core,
        Edit {
            replace_properties: true,
            ..sets(json!({ "title": "mine again", "body": "late" }))
        },
    );
    store::record_read(
        &core.conn().unwrap(),
        &text.id,
        &json!({ "properties": { "title": "mine", "body": "body" } }),
    )
    .unwrap();
    answered(&core, &first, &now(NOTE, 2, "mine"));
    assert_eq!(base(&core, &text), Some(2));
    answered(&core, &second, &now(EVENT, 4, "mine"));
    assert_eq!(base(&core, &text), Some(2));
}

#[test]
fn an_edit_of_a_field_both_types_declare_moves_onto_the_answer() {
    let core = copy();
    let first = queue(&core, sets(json!({ "title": "mine" })));
    let second = queue(&core, sets(json!({ "title": "mine again" })));
    answered(&core, &first, &now(EVENT, 3, "mine"));
    assert_eq!(base(&core, &second), Some(3));
}

#[test]
fn edits_behind_this_devices_own_type_move_go_on_each_answer() {
    for exact in [false, true] {
        let core = copy();
        let title = queue(&core, sets(json!({ "title": "mine" })));
        let moved = queue(&core, to_event());
        let new_text = queue(
            &core,
            Edit {
                exact,
                ..sets(json!({ "description": "about" }))
            },
        );
        let old_text = queue(&core, sets(json!({ "body": "more" })));
        answered(&core, &title, &now(NOTE, 2, "mine"));
        for edit in [&moved, &new_text, &old_text] {
            assert_eq!(base(&core, edit), Some(2), "exact {exact}: {}", edit.body);
        }
        answered(&core, &moved, &now(EVENT, 3, "mine"));
        for edit in [&new_text, &old_text] {
            assert_eq!(base(&core, edit), Some(3), "exact {exact}: {}", edit.body);
        }
    }
}

#[test]
fn an_edit_that_records_no_type_moves_onto_the_answer() {
    let core = copy();
    let title = queue(&core, sets(json!({ "title": "mine" })));
    let text = queue(&core, sets(json!({ "body": "late" })));
    core.conn()
        .unwrap()
        .execute(
            "UPDATE queue SET read = json_remove(read, '$.type') WHERE id = ?1",
            [&text.id],
        )
        .unwrap();
    answered(&core, &title, &now(EVENT, 3, "mine"));
    assert_eq!(base(&core, &text), Some(3));
}

#[test]
fn text_behind_a_keyed_create_waits_where_the_item_was_moved_to_a_type_without_its_field() {
    for (r#type, expected) in [(EVENT, 1), (NOTE, 3)] {
        let core = copy();
        let create = core
            .create_item(&Draft {
                r#type: NOTE.into(),
                source: Some("test".into()),
                source_id: Some("key".into()),
                properties: sets(json!({ "title": "title", "body": "body" })).properties,
                ..Default::default()
            })
            .unwrap();
        let id = create.item_id.clone().unwrap();
        let text = core
            .update_item(
                &id,
                &Edit {
                    base_version: Some(0),
                    ..sets(json!({ "body": "late" }))
                },
            )
            .unwrap();
        let mut item = now(r#type, 3, "title");
        item.id = id.clone();
        let at = AnsweredAt {
            version: 3,
            item: Some(&item),
            made: None,
            print: None,
            landed: Some(Landed {
                unshown: Base {
                    version: 1,
                    print: None,
                },
                held: Vec::new(),
            }),
        };
        let conn = core.conn().unwrap();
        move_edits_behind(&conn, &create, Verdict::Accepted, false, &id, &at).unwrap();
        drop(conn);
        assert_eq!(base(&core, &text), Some(expected), "{type}");
    }
}
