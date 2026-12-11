use std::sync::Arc;

use serde_json::{Value, json};

use crate::hydrate_refill_tests::{
    aged_out, aged_out_after, first_fill_interrupted, head, hydrate, page, pinned_row, put,
    refill_pages, replay, row,
};
use crate::scripted::{self, Answer, Scripted};
use crate::{Core, CoreError, ItemState, QueuedWrite, WriteKind, store};

const BINNED: &str = "binned";

fn trashed(id: &str) -> Value {
    let mut binned = row(id, 1, &[]);
    binned["item"]["state"] = "trashed".into();
    binned["item"]["trashed_at"] = "2026-01-01T00:00:00Z".into();
    binned
}

fn held_state(core: &Core, id: &str) -> Option<ItemState> {
    store::items_by_ids(&core.conn().unwrap(), &[id.to_string()])
        .unwrap()
        .pop()
        .map(|item| item.state)
}

fn assert_by_id(queued: &QueuedWrite, id: &str) {
    assert_eq!(queued.kind, WriteKind::RestoreItem);
    assert_eq!(queued.item_id.as_deref(), Some(id));
    assert_eq!(
        queued.base_version, None,
        "a restore by id names no version"
    );
    assert_eq!(queued.body, json!({}));
}

fn restores(core: &Core) -> Vec<QueuedWrite> {
    core.queue()
        .unwrap()
        .into_iter()
        .filter(|write| write.kind == WriteKind::RestoreItem)
        .collect()
}

fn refused_twice(core: &Core, id: &str) {
    let before = core.queue().unwrap().len();
    assert!(
        matches!(core.restore_item(id), Err(CoreError::Invalid(_))),
        "a second restore of {id} was not refused invalid"
    );
    assert_eq!(core.queue().unwrap().len(), before);
}

fn being_removed(core: &Core, id: &str) {
    let hold = {
        let conn = core.conn().unwrap();
        core.hold_removing(&conn, vec![id.into()], store::Removing::Purge)
            .unwrap()
    };
    match core.restore_item(id) {
        Err(CoreError::Validation { code, .. }) => assert_eq!(code, "item_being_removed"),
        other => panic!("{other:?}"),
    }
    drop(hold);
}

fn restored(id: &str) -> Answer {
    scripted::certified(scripted::json(200, &row(id, 2, &[]).to_string()))
}

fn sent_restores(server: &Scripted, id: &str) -> Vec<scripted::Seen> {
    server
        .seen(&format!("/items/{id}/restore"))
        .into_iter()
        .filter(|seen| seen.method == "POST")
        .collect()
}

fn drains_restores(core: &Core, server: &Scripted, ids: &[&str]) {
    for id in ids {
        server.on(&format!("/items/{id}/restore"), vec![restored(id)]);
        server.on(&format!("/items/{id}"), vec![restored(id)]);
    }
    core.drain().unwrap();
    for id in ids {
        let sent = sent_restores(server, id);
        assert_eq!(sent.len(), 1, "{:?}", server.paths());
        assert_eq!(sent[0].body, b"{}");
    }
    let verdicts: Vec<_> = restores(core).iter().map(|write| write.verdict).collect();
    assert_eq!(verdicts, vec![Some(crate::Verdict::Accepted); ids.len()]);
}

#[test]
fn a_restore_part_way_through_a_first_fill_is_queued_by_id_and_sent_once_the_copy_is_whole() {
    let server = Scripted::start();
    let core = first_fill_interrupted(&server);
    assert_eq!(
        core.add_tag(BINNED, "mine"),
        Err(CoreError::HydrationIncomplete),
        "the witness: a write to an item the copy does not hold is refused while it fills"
    );

    let queued = core.restore_item(BINNED).unwrap();
    assert_by_id(&queued, BINNED);
    assert_eq!(
        held_state(&core, BINNED),
        None,
        "the restore entered the item"
    );
    refused_twice(&core, BINNED);
    being_removed(&core, "other-binned");
    assert_eq!(core.queue().unwrap().len(), 1);
    assert_eq!(core.drain().unwrap_err(), CoreError::HydrationIncomplete);
    assert!(sent_restores(&server, BINNED).is_empty());

    server.on("/items", vec![page(vec![row("held", 1, &[])], None)]);
    server.on(
        "/events",
        vec![head("10"), replay(vec![], "10"), replay(vec![], "10")],
    );
    hydrate(&core).unwrap();
    assert_eq!(held_state(&core, BINNED), None);
    drains_restores(&core, &server, &[BINNED]);
}

#[test]
fn a_restore_while_the_copy_is_stale_is_queued_by_id_and_sent_after_the_refill() {
    let server = Scripted::start();
    let core = aged_out(&server);
    assert_eq!(
        core.add_tag(BINNED, "mine"),
        Err(CoreError::HydrationIncomplete),
        "the witness: a write to an item the copy does not hold is refused while it is stale"
    );

    let queued = core.restore_item(BINNED).unwrap();
    assert_by_id(&queued, BINNED);
    assert_eq!(
        held_state(&core, BINNED),
        None,
        "the restore entered the item"
    );
    refused_twice(&core, BINNED);
    being_removed(&core, "other-binned");
    assert_eq!(core.queue().unwrap().len(), 1);
    let asked = server.asked();
    assert!(core.drain().is_err());
    assert_eq!(
        server.asked(),
        asked,
        "a drain of a stale copy sent a write"
    );

    server.on("/items", refill_pages());
    server.on("/items/bulk-get", vec![pinned_row()]);
    server.on("/events", vec![head("60"), replay(vec![], "60")]);
    hydrate(&core).unwrap();
    assert_eq!(held_state(&core, BINNED), None);
    drains_restores(&core, &server, &[BINNED]);
}

#[test]
fn a_restore_of_a_held_item_in_a_copy_not_whole_moves_it_to_active_as_before() {
    let server = Scripted::start();
    let filling = first_fill_interrupted(&server);
    put(&filling, &[trashed(BINNED)]);
    let queued = filling.restore_item(BINNED).unwrap();
    assert_eq!(queued.kind, WriteKind::RestoreItem);
    assert_eq!(held_state(&filling, BINNED), Some(ItemState::Active));

    let server = Scripted::start();
    let stale = aged_out_after(&server, crate::stop_tests::copy(&server), |core| {
        put(core, &[trashed(BINNED)]);
    });
    stale.restore_item(BINNED).unwrap();
    assert_eq!(held_state(&stale, BINNED), Some(ItemState::Active));
}

fn expired(server: &Scripted) -> Arc<Core> {
    let core = aged_out_after(server, crate::stop_tests::copy(server), |core| {
        put(core, &[trashed("held-binned")]);
    });
    crate::reach::expire(&core.conn().unwrap()).unwrap();
    assert_eq!(core.status().unwrap().hydration, crate::Hydration::Expired);
    core
}

#[test]
fn a_restore_while_the_copy_is_expired_is_queued_by_id_held_or_not_and_sent_once_it_is_whole() {
    let server = Scripted::start();
    let core = expired(&server);
    assert_eq!(
        core.delete_item("kept"),
        Err(CoreError::HydrationIncomplete),
        "the witness: an expired copy refuses a write to an item it holds"
    );

    let unheld = core.restore_item(BINNED).unwrap();
    assert_by_id(&unheld, BINNED);
    assert_eq!(
        held_state(&core, BINNED),
        None,
        "the restore entered the item"
    );
    let held = core.restore_item("held-binned").unwrap();
    assert_by_id(&held, "held-binned");
    assert_eq!(
        held_state(&core, "held-binned"),
        Some(ItemState::Trashed),
        "an expired copy moved the row it holds"
    );
    refused_twice(&core, BINNED);
    refused_twice(&core, "held-binned");
    being_removed(&core, "other-binned");
    assert_eq!(core.queue().unwrap().len(), 2);
    let asked = server.asked();
    assert!(matches!(core.drain(), Err(CoreError::CopyExpired { .. })));
    assert_eq!(
        server.asked(),
        asked,
        "a drain of an expired copy sent a write"
    );

    server.on("/items", refill_pages());
    server.on("/items/bulk-get", vec![pinned_row()]);
    server.on("/events", vec![head("60"), replay(vec![], "60")]);
    let refilled = hydrate(&core).unwrap();
    assert!(
        !refilled.in_place,
        "an expired copy is filled again from empty"
    );
    assert_eq!(
        held_state(&core, "held-binned"),
        None,
        "the fill clears the row a waiting restore names, and the restore still goes"
    );
    drains_restores(&core, &server, &[BINNED, "held-binned"]);
}

#[test]
fn a_restore_queued_while_the_copy_is_expired_outlives_a_restart_and_goes_once_it_is_whole() {
    let server = Scripted::start();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    {
        let core = crate::stop_tests::copy_in_keyed(&server, dir.path(), "k");
        crate::reach::expire(&core.conn().unwrap()).unwrap();
        assert_by_id(&core.restore_item(BINNED).unwrap(), BINNED);
    }
    let core = Core::open(
        &path,
        Some(crate::Server {
            url: server.url(),
            key: "k".into(),
        }),
    )
    .unwrap();
    assert_eq!(core.status().unwrap().hydration, crate::Hydration::Expired);
    assert_eq!(
        restores(&core).len(),
        1,
        "the restore did not outlive the restart"
    );
    refused_twice(&core, BINNED);

    server.on("/items", vec![page(vec![row("held", 1, &[])], None)]);
    server.on(
        "/events",
        vec![head("10"), replay(vec![], "10"), replay(vec![], "10")],
    );
    hydrate(&core).unwrap();
    drains_restores(&core, &server, &[BINNED]);
}

#[test]
fn a_restore_by_id_in_an_expired_copy_waits_on_the_items_untaken_create() {
    let server = Scripted::start();
    let core = crate::stop_tests::copy(&server);
    let created = core
        .create_item(&crate::Draft {
            r#type: "core.note".into(),
            properties: serde_json::from_value(json!({"title": "x"})).unwrap(),
            ..Default::default()
        })
        .unwrap();
    let id = created.item_id.clone().unwrap();
    core.delete_item(&id).unwrap();
    crate::reach::expire(&core.conn().unwrap()).unwrap();
    let restore = core.restore_item(&id).unwrap();
    assert_by_id(&restore, &id);
    assert_eq!(restore.depends_on, vec![created.id]);
}
