//! A write whose base the server has not proven: released from `ancestor_unavailable`, or queued before the store kept fingerprints.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::model::{BlockedReason, Item, Verdict};
use crate::scripted::{self, Answer, Scripted, certified};
use crate::stop_tests::{copy, copy_in_keyed, holding_a_catalog, scripted_copy};
use crate::{Core, Server, store};

const ITEM: &str = "01a1f3ff-ea0f-7520-83bc-0e845f473eed";
const AT: &str = "2026-01-01T00:00:00Z";

fn door() -> String {
    format!("/items/{ITEM}")
}

fn wire(version: i64, title: &str, state: &str) -> Value {
    json!({
        "id": ITEM, "type": "core.note",
        "properties": { "title": title, "body": "" },
        "state": state, "tier": "library", "version": version, "schema_version": 1,
        "source": "test", "occurred_at": AT, "created_at": AT, "updated_at": AT,
    })
}

fn item(version: i64, title: &str) -> Item {
    Item::from_wire(
        serde_json::from_value(wire(version, title, "active")).unwrap(),
        Vec::new(),
    )
    .unwrap()
}

fn print(title: &str) -> String {
    item(1, title).fingerprint().unwrap()
}

fn read(version: i64, title: &str) -> Answer {
    certified(scripted::json(
        200,
        &json!({ "item": wire(version, title, "active"), "metadata": { "tags": [] }, "listed": true })
            .to_string(),
    ))
}

fn history(versions: &[(i64, &str)]) -> Answer {
    let data: Vec<Value> = versions
        .iter()
        .map(|(version, title)| {
            let mut snapshot = wire(*version, title, "active");
            snapshot["fingerprint"] = print(title).into();
            snapshot
        })
        .collect();
    certified(scripted::json(
        200,
        &json!({ "data": data, "next_cursor": null }).to_string(),
    ))
}

fn written(version: i64, title: &str) -> Answer {
    certified(scripted::json(
        200,
        &json!({ "item": wire(version, title, "active") }).to_string(),
    ))
}

fn copy_written(id: &str) -> Answer {
    let mut copy = wire(1, "mine", "active");
    copy["id"] = id.into();
    certified(scripted::json(201, &json!({ "item": copy }).to_string()))
}

fn sent(server: &Scripted, method: &str, path: &str) -> Vec<(String, Value)> {
    server
        .seen(path)
        .into_iter()
        .filter(|seen| seen.method == method)
        .map(|seen| {
            (
                seen.query,
                serde_json::from_slice(&seen.body).unwrap_or(Value::Null),
            )
        })
        .collect()
}

fn verdict(core: &Core, id: &str) -> (Option<Verdict>, Option<String>) {
    let row = store::queued_write(&core.conn().unwrap(), id)
        .unwrap()
        .unwrap();
    (row.verdict, row.reason)
}

fn blocked(reason: BlockedReason) -> (Option<Verdict>, Option<String>) {
    (Some(Verdict::Blocked), Some(reason.as_str().into()))
}

fn take(core: &Core, version: i64, title: &str) {
    let conn = core.conn().unwrap();
    let catalog = crate::catalog::load(&conn).unwrap();
    store::put_server_item(&conn, &item(version, title).as_wire(), Some(&[]), &catalog).unwrap();
}

fn edit(core: &Core, base: i64) -> String {
    core.update_item(
        ITEM,
        &crate::Edit {
            properties: json!({ "title": "mine" }).as_object().unwrap().clone(),
            base_version: Some(base),
            ..crate::Edit::default()
        },
    )
    .unwrap()
    .id
}

fn refused_unproven(core: &Core, server: &Scripted) -> String {
    holding_a_catalog(core);
    take(core, 1, "base");
    let queued = edit(core, 1);
    server.on(
        &door(),
        vec![certified(scripted::refusal(409, "ancestor_unavailable"))],
    );
    core.drain().unwrap();
    assert_eq!(
        verdict(core, &queued),
        blocked(BlockedReason::AncestorUnavailable)
    );
    queued
}

#[test]
fn an_edit_released_from_ancestor_unavailable_goes_as_queued_once_a_read_proves_its_base() {
    for (label, answers, at) in [
        ("the server's item is the base", vec![read(1, "base")], 2),
        (
            "the server's history holds the base",
            vec![read(2, "theirs")],
            3,
        ),
    ] {
        let server = Scripted::start();
        let core = copy(&server);
        let queued = refused_unproven(&core, &server);
        core.release(&queued).unwrap();
        let mut answers = answers;
        answers.extend([written(at, "mine"), read(at, "mine")]);
        server.on(&door(), answers);
        if label.contains("history") {
            server.on(
                &format!("{}/versions", door()),
                vec![history(&[(1, "base")])],
            );
        }
        core.drain().unwrap();

        let patches = sent(&server, "PATCH", &door());
        assert_eq!(patches.len(), 2, "{label}: {:?}", server.paths());
        assert_eq!(patches[1].1["fingerprint"], print("base"), "{label}");
        assert_eq!(patches[1].1["version"], 1, "{label}");
        assert!(
            sent(&server, "POST", "/items").is_empty(),
            "{label}: a copy was asked for an edit whose base the server proves"
        );
        assert_eq!(
            verdict(&core, &queued).0,
            Some(Verdict::Accepted),
            "{label}"
        );
    }
}

#[test]
fn an_edit_released_from_ancestor_unavailable_goes_as_a_copy_where_the_server_holds_other_text_at_its_base()
 {
    let server = Scripted::start();
    let core = copy(&server);
    let queued = refused_unproven(&core, &server);
    core.release(&queued).unwrap();
    let copy_id = store::restored::recovery(&core.conn().unwrap(), &queued)
        .unwrap()
        .unwrap()
        .copy_id;
    server.on(&door(), vec![read(1, "other"), read(1, "other")]);
    server.on("/items", vec![copy_written(&copy_id)]);
    core.drain().unwrap();

    assert_eq!(sent(&server, "PATCH", &door()).len(), 1);
    let posts = sent(&server, "POST", "/items");
    assert_eq!(posts.len(), 1, "{:?}", server.paths());
    assert_eq!(posts[0].1["conflicted_copy_of"], ITEM);
    assert_eq!(posts[0].1["properties"]["title"], "mine");
    assert_eq!(verdict(&core, &queued).0, Some(Verdict::Conflicted));
}

/// A store at schema 18 holding the writes `queue` makes, opened again by this build.
fn upgraded(server: &Scripted, queue: impl FnOnce(&Core)) -> (Arc<Core>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    {
        let core = copy_in_keyed(server, dir.path(), "k");
        holding_a_catalog(&core);
        queue(&core);
    }
    store::testing::as_schema_18(&dir.path().join("core.sqlite"));
    let core = Core::open(
        dir.path().join("core.sqlite"),
        Some(Server {
            url: server.url(),
            key: "k".into(),
        }),
    )
    .unwrap();
    (scripted_copy(server, core), dir)
}

#[test]
fn a_write_queued_before_the_upgrade_names_the_base_the_copy_holds_and_drains() {
    let server = Scripted::start();
    let mut queued = String::new();
    let (core, _dir) = upgraded(&server, |core| {
        take(core, 1, "base");
        queued = edit(core, 1);
    });
    assert_eq!(verdict(&core, &queued), (None, None));
    server.on(&door(), vec![written(2, "mine"), read(2, "mine")]);
    core.drain().unwrap();
    let patches = sent(&server, "PATCH", &door());
    assert_eq!(patches.len(), 1, "{:?}", server.paths());
    assert_eq!(patches[0].1["fingerprint"], print("base"));
    assert_eq!(verdict(&core, &queued).0, Some(Verdict::Accepted));
}

#[test]
fn a_write_queued_before_the_upgrade_whose_base_the_copy_lacks_waits_blocked_and_is_decided_from_a_read()
 {
    let server = Scripted::start();
    let (mut update, mut removal) = (String::new(), String::new());
    let (core, _dir) = upgraded(&server, |core| {
        take(core, 1, "base");
        update = edit(core, 1);
        take(core, 2, "theirs");
        removal = core.delete_item(ITEM).unwrap().id;
        core.conn()
            .unwrap()
            .execute(
                "UPDATE queue SET base_version = 1, payload = '{\"version\":1}' WHERE id = ?1",
                [&removal],
            )
            .unwrap();
    });
    assert_eq!(
        verdict(&core, &update),
        blocked(BlockedReason::ServerRestored),
        "an edit whose base the copy no longer holds was left to go with no fingerprint"
    );
    assert_eq!(
        verdict(&core, &removal),
        blocked(BlockedReason::ServerRestored)
    );
    core.drain().unwrap();
    assert!(sent(&server, "PATCH", &door()).is_empty());
    assert!(sent(&server, "DELETE", &door()).is_empty());

    // The edit's base is unproven, so it goes as a copy.
    let copy_id = store::restored::recovery(&core.conn().unwrap(), &update)
        .unwrap()
        .unwrap()
        .copy_id;
    core.release(&update).unwrap();
    server.on(&door(), vec![read(2, "theirs"), read(2, "theirs")]);
    server.on("/items", vec![copy_written(&copy_id)]);
    core.drain().unwrap();
    assert_eq!(
        sent(&server, "POST", "/items").len(),
        1,
        "{:?}",
        server.paths()
    );
    assert_eq!(verdict(&core, &update).0, Some(Verdict::Conflicted));

    // The removal names what a read of the server's item gives.
    core.release(&removal).unwrap();
    server.on(
        &door(),
        vec![
            read(2, "theirs"),
            certified(scripted::json(200, "{}")),
            certified(scripted::json(
                200,
                &json!({ "item": wire(3, "theirs", "trashed"), "metadata": { "tags": [] }, "listed": true })
                    .to_string(),
            )),
        ],
    );
    core.drain().unwrap();
    core.drain().unwrap();
    let deletes = sent(&server, "DELETE", &door());
    assert_eq!(deletes.len(), 1, "{:?}", server.paths());
    assert!(deletes[0].0.contains("version=2"), "{}", deletes[0].0);
    assert!(
        deletes[0].0.contains(&format!(
            "fingerprint={}",
            print("theirs").replace(':', "%3A")
        )),
        "{}",
        deletes[0].0
    );
}

#[test]
fn writes_queued_before_the_upgrade_on_the_version_the_copy_holds_each_name_its_fingerprint() {
    let server = Scripted::start();
    let (mut first, mut second) = (String::new(), String::new());
    let (core, _dir) = upgraded(&server, |core| {
        take(core, 1, "base");
        first = edit(core, 1);
        second = edit(core, 1);
    });
    for write in [&first, &second] {
        assert_eq!(verdict(&core, write), (None, None));
        assert_eq!(
            store::base_fingerprint(&core.conn().unwrap(), write).unwrap(),
            Some(print("base"))
        );
    }
}
