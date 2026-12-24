use std::sync::atomic::AtomicBool;

use super::choosing::{Found, candidates, led, sent_in_order, tag_of};
use super::reading::{Held, LISTING_PAGES, capture, found, read};
use super::*;
use crate::Core;
use crate::drain::read_back::ReachChange;
use crate::drain::report::DrainReport;
use crate::error::CoreError;
use crate::model::{Draft, ItemState};
use crate::reach;
use crate::scripted::{self, Scripted};

/// A copy with `count` notes queued to create, and nothing to pull.
fn creating(server: &Scripted, count: usize) -> (tempfile::TempDir, Core) {
    tagged(server, count, &[])
}

/// As `creating`, each note naming `tags`.
fn tagged(server: &Scripted, count: usize, tags: &[&str]) -> (tempfile::TempDir, Core) {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(
        dir.path().join("core.sqlite"),
        Some(crate::Server {
            url: server.url(),
            key: "k".into(),
        }),
    )
    .unwrap();
    {
        let conn = core.conn().unwrap();
        store::meta_set(&conn, store::META_EVENT_CURSOR, "10").unwrap();
        store::meta_set(&conn, reach::FENCE, &"a".repeat(64)).unwrap();
        store::meta_set(&conn, store::META_INSTANCE_ID, scripted::INSTANCE).unwrap();
        store::meta_set(&conn, store::META_SLICE_TYPES, "[\"core.note\"]").unwrap();
        store::meta_set(&conn, store::META_SLICE_TIER, "library").unwrap();
    }
    for at in 0..count {
        core.create_item(&Draft {
            r#type: "core.note".into(),
            properties: serde_json::json!({ "title": format!("Note {at}"), "body": "text" })
                .as_object()
                .unwrap()
                .clone(),
            tags: tags.iter().map(|tag| tag.to_string()).collect(),
            ..Default::default()
        })
        .unwrap();
    }
    (dir, core)
}

/// `queue-and-verdicts/page-not-authorized`, where renewal is refused
/// for good and where it fails for now.
#[test]
fn a_page_whose_credential_cannot_be_renewed_leaves_every_write_unsent() {
    for error in [
        CoreError::SignedOut {
            origin: "https://marfa.example".into(),
        },
        CoreError::StorageFull("fixture disk full".into()),
    ] {
        let server = Scripted::start();
        let (_dir, core) = creating(&server, FLOOR + 1);
        server.on("/items/bulk", vec![scripted::refusal(401, "unauthorized")]);
        core.renew_credential_with(Box::new(move |_| Err(error.clone())));

        let drained = core.drain();

        assert_eq!(server.seen("/items/bulk").len(), 1, "{drained:?}");
        assert!(
            matches!(
                &drained,
                Err(CoreError::RenewalFailed(_))
                    | Ok(DrainReport {
                        unavailable: Some(_),
                        ..
                    })
            ),
            "{drained:?}"
        );
        let queued = core.queue().unwrap();
        assert_eq!(queued.len(), FLOOR + 1);
        let conn = core.conn().unwrap();
        // Witness: every row this checks is one the page carried.
        for row in &queued {
            assert!(store::unsent(&conn, &row.id).unwrap(), "{row:?}");
            assert_eq!((row.verdict, row.refusals), (None, 0));
        }
    }
}

/// `queue-and-verdicts/create-pages`: a write ahead of the creates, here
/// an edit to the first, holds none of them out of the page.
#[test]
fn creates_queued_behind_a_write_that_is_not_a_create_go_in_a_page() {
    let server = Scripted::start();
    let (_dir, core) = creating(&server, FLOOR + 1);
    let first = core.queue().unwrap()[0].item_id.clone().unwrap();
    let mut edit = crate::model::Edit {
        base_version: Some(0),
        ..Default::default()
    };
    edit.properties.insert("title".into(), "Renamed".into());
    core.update_item(&first, &edit).unwrap();
    for at in 0..FLOOR {
        core.create_item(&Draft {
            r#type: "core.note".into(),
            properties: serde_json::json!({ "title": format!("Later {at}") })
                .as_object()
                .unwrap()
                .clone(),
            ..Default::default()
        })
        .unwrap();
    }
    server.on("/items/bulk", vec![scripted::refusal(403, "forbidden")]);

    let _ = core.drain();

    let pages = server.seen("/items/bulk");
    assert_eq!(pages.len(), 1);
    let page: serde_json::Value = serde_json::from_slice(&pages[0].body).unwrap();
    assert_eq!(page["items"].as_array().unwrap().len(), 2 * FLOOR + 1);
}

/// A limited page says what the server did and for how long, and the
/// drain keeps the wait.
#[test]
fn a_limited_page_says_the_server_is_limiting_requests_and_for_how_long() {
    let server = Scripted::start();
    let (_dir, core) = creating(&server, FLOOR + 1);
    server.on(
        "/items/bulk",
        vec![scripted::Answer::Json {
            status: 429,
            body: r#"{"error":{"code":"rate_limited","message":"scripted"}}"#.into(),
            headers: vec![("Retry-After".into(), "7".into())],
        }],
    );

    let drained = core.drain().unwrap();

    assert_eq!(
        drained.unavailable.as_deref(),
        Some("the server is limiting requests (429) and asked for a wait of 7s")
    );
    assert_eq!(drained.retry_after_seconds, Some(7));
    assert_eq!(server.seen("/items/bulk").len(), 1);
}

#[test]
fn a_limited_page_leaves_the_tags_it_carried_unsent_and_unanswered() {
    let server = Scripted::start();
    let (_dir, core) = tagged(&server, FLOOR + 1, &["alpha", "beta"]);
    server.on(
        "/items/bulk",
        vec![scripted::Answer::Json {
            status: 429,
            body: r#"{"error":{"code":"rate_limited","message":"scripted"}}"#.into(),
            headers: vec![("Retry-After".into(), "7".into())],
        }],
    );

    let drained = core.drain().unwrap();

    assert!(drained.limited);
    let seen = server.seen("/items/bulk");
    let page: serde_json::Value = serde_json::from_slice(&seen[0].body).unwrap();
    assert_eq!(
        page["items"][0]["tags"],
        serde_json::json!(["alpha", "beta"])
    );
    let conn = core.conn().unwrap();
    let queue = store::queued_writes(&conn).unwrap();
    assert_eq!(queue.len(), (FLOOR + 1) * 3);
    for row in &queue {
        // A tag waits on its create, which a later pass clears.
        let waits = row.kind == WriteKind::AddTag && row.verdict == Some(Verdict::Blocked);
        assert!(row.verdict.is_none() || waits, "{row:?}");
        assert!(store::unsent(&conn, &row.id).unwrap(), "{row:?}");
    }
    assert!(server.seen("/items/").is_empty());
}

#[test]
fn tags_behind_another_write_to_the_item_stay_on_their_own_doors() {
    let server = Scripted::start();
    let (_dir, core) = tagged(&server, FLOOR, &["alpha"]);
    let first = core.queue().unwrap()[0].item_id.clone().unwrap();
    core.remove_tag(&first, "alpha").unwrap();
    core.add_tag(&first, "beta").unwrap();
    let all = store::queued_writes(&core.conn().unwrap()).unwrap();
    let mut answers = all
        .iter()
        .map(|row| (row.id.clone(), row.verdict))
        .collect();
    let rows = all.iter().map(|row| (row.id.as_str(), row)).collect();
    let landing = store::pending_landings(&core.conn().unwrap()).unwrap();
    let found = candidates(
        &core,
        Lane::Items,
        &Standing {
            all: &all,
            rows: &rows,
            answers: &mut answers,
            landing: &landing,
        },
        None,
    )
    .unwrap()
    .ready;
    assert_eq!(found.len(), FLOOR);
    let carried: Vec<Vec<&str>> = found
        .iter()
        .map(|candidate| {
            candidate
                .tags
                .iter()
                .filter_map(|row| tag_of(row))
                .collect()
        })
        .collect();
    // The second tag is queued behind the removal of the first.
    assert_eq!(carried[0], vec!["alpha"]);
    assert!(carried[1..].iter().all(|tags| tags == &vec!["alpha"]));
}

fn edge_json(row: &QueuedWrite) -> serde_json::Value {
    serde_json::json!({
        "id": row.edge_id,
        "from_id": row.body["from_id"],
        "to_id": row.body["to_id"],
        "edge_type": "references",
        "properties": {},
        "version": 1,
        "created_at": "2026-01-01T00:00:00Z",
        "updated_at": "2026-01-01T00:00:00Z",
    })
}

fn item_json(id: &str, edges: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "type": "core.note",
        "properties": {},
        "state": "active",
        "tier": "library",
        "version": 1,
        "schema_version": 1,
        "source": "test",
        "occurred_at": "2026-01-01T00:00:00Z",
        "created_at": "2026-01-01T00:00:00Z",
        "updated_at": "2026-01-01T00:00:00Z",
        "last_activity_at": "2026-01-01T00:00:00Z",
        "edges": edges,
    })
}

/// A host with `count` notes behind it, and an edge to each.
fn linking(server: &Scripted, count: usize) -> (tempfile::TempDir, Core, Vec<QueuedWrite>) {
    let (dir, core) = creating(server, count + 1);
    let notes: Vec<String> = core
        .queue()
        .unwrap()
        .iter()
        .filter_map(|row| row.item_id.clone())
        .collect();
    let edges = notes[1..]
        .iter()
        .map(|to| {
            core.create_edge(&crate::model::EdgeDraft {
                from_id: notes[0].clone(),
                to_id: to.clone(),
                edge_type: "references".into(),
                ..Default::default()
            })
            .unwrap()
        })
        .collect();
    (dir, core, edges)
}

/// `queue-and-verdicts/page-read-back`: the first page of an item's
/// edges of a type holds 50 at most (`edges/hydrate-cap`), and the rest
/// of the listing is read from the cursor that page names.
#[test]
fn an_edge_past_the_first_page_of_its_hosts_edges_is_read_from_the_rest_of_the_listing() {
    let server = Scripted::start();
    let (_dir, core, edges) = linking(&server, 3);
    let host = edges[0].body["from_id"].as_str().unwrap().to_string();
    server.on(
        "/items/bulk-get",
        vec![scripted::certified(scripted::json(
            200,
            &serde_json::json!({
                "data": [item_json(&host, serde_json::json!({
                    "references": { "data": [edge_json(&edges[0])], "next_cursor": "c1" }
                }))],
                "metadata": [{ "item_id": host, "tags": [] }],
                "listed": [true],
            })
            .to_string(),
        ))],
    );
    server.on(
        &format!("/items/{host}/edges"),
        vec![
            scripted::certified(scripted::json(
                200,
                &serde_json::json!({ "data": [edge_json(&edges[1])], "next_cursor": "c2" })
                    .to_string(),
            )),
            scripted::certified(scripted::json(
                200,
                &serde_json::json!({ "data": [edge_json(&edges[2])], "next_cursor": null })
                    .to_string(),
            )),
        ],
    );
    let rows: Vec<&QueuedWrite> = edges.iter().collect();
    let (context, before) = capture(&core, &ReachChange::default(), Lane::Edges, &rows).unwrap();

    let held = read(&core, &AtomicBool::new(false), &context, Lane::Edges, &rows).unwrap();

    for row in &rows {
        assert!(
            found(Lane::Edges, row, &held, &context, &before).is_some(),
            "{row:?}"
        );
    }
    let listed = server.seen(&format!("/items/{host}/edges"));
    assert_eq!(listed.len(), 2);
    assert!(listed[0].query.contains("cursor=c1"), "{}", listed[0].query);
    assert!(listed[1].query.contains("cursor=c2"), "{}", listed[1].query);
}

/// Where the edge is not in a block that names no cursor, the server made
/// none, and no listing is read.
#[test]
fn an_edge_a_whole_block_leaves_out_is_left_to_the_walk_with_no_listing_read() {
    let server = Scripted::start();
    let (_dir, core, edges) = linking(&server, 2);
    let host = edges[0].body["from_id"].as_str().unwrap().to_string();
    server.on(
        "/items/bulk-get",
        vec![scripted::certified(scripted::json(
            200,
            &serde_json::json!({
                "data": [item_json(&host, serde_json::json!({
                    "references": { "data": [edge_json(&edges[0])], "next_cursor": null }
                }))],
                "metadata": [{ "item_id": host, "tags": [] }],
                "listed": [true],
            })
            .to_string(),
        ))],
    );
    let rows: Vec<&QueuedWrite> = edges.iter().collect();
    let (context, before) = capture(&core, &ReachChange::default(), Lane::Edges, &rows).unwrap();

    let held = read(&core, &AtomicBool::new(false), &context, Lane::Edges, &rows).unwrap();

    assert!(found(Lane::Edges, rows[0], &held, &context, &before).is_some());
    assert!(found(Lane::Edges, rows[1], &held, &context, &before).is_none());
    assert!(server.seen(&format!("/items/{host}/edges")).is_empty());
}

/// An edge whose ends are creates the walk sends on their own doors is
/// held for a pass after them, and none of the others is.
#[test]
fn edges_waiting_on_creates_the_walk_sends_are_deferred_where_nothing_follows_them() {
    let server = Scripted::start();
    let (_dir, core, edges) = linking(&server, FLOOR + 1);
    // An edit queued behind an edge's create: that edge stays on the walk.
    core.update_edge(
        edges[0].edge_id.as_deref().unwrap(),
        &crate::model::EdgeEdit {
            properties: serde_json::json!({ "note": "x" })
                .as_object()
                .unwrap()
                .clone(),
            base_version: Some(0),
            ..Default::default()
        },
    )
    .unwrap();
    let all = store::queued_writes(&core.conn().unwrap()).unwrap();
    let mut answers = all
        .iter()
        .map(|row| (row.id.clone(), row.verdict))
        .collect();
    let rows = all.iter().map(|row| (row.id.as_str(), row)).collect();
    let landing = store::pending_landings(&core.conn().unwrap()).unwrap();
    let standing = Standing {
        all: &all,
        rows: &rows,
        answers: &mut answers,
        landing: &landing,
    };

    let led = led(&standing);
    let off = candidates(&core, Lane::Edges, &standing, None).unwrap();
    let on = candidates(&core, Lane::Edges, &standing, Some(&led)).unwrap();

    // The witness: the same rows are ready once their ends are answered.
    assert!(off.ready.is_empty() && off.deferrable.is_empty());
    assert_eq!(on.deferrable.len(), FLOOR);
    assert!(on.deferrable.iter().all(|row| row.id != edges[0].id));
    let ends: Vec<String> = all
        .iter()
        .filter(|row| row.kind == WriteKind::CreateItem)
        .map(|row| row.id.clone())
        .collect();
    for end in ends {
        standing.answers.insert(end, Some(Verdict::Accepted));
    }
    let answered = candidates(&core, Lane::Edges, &standing, Some(&led)).unwrap();
    assert_eq!(answered.ready.len(), FLOOR + 1);
    assert!(answered.deferrable.is_empty());
}

#[test]
fn an_edge_an_earlier_create_under_a_source_key_could_replace_goes_in_no_page() {
    let server = Scripted::start();
    let (_dir, core, _) = linking(&server, FLOOR + 1);
    let note = |source_id: Option<&str>, source: Option<&str>, edges: &[(&str, &str)]| {
        let draft = Draft {
            r#type: "core.note".into(),
            source: source.map(str::to_string),
            source_id: source_id.map(str::to_string),
            edges: edges
                .iter()
                .map(|(kind, to)| (kind.to_string(), vec![to.to_string()]))
                .collect(),
            ..Default::default()
        };
        core.create_item(&draft).unwrap().item_id.unwrap()
    };
    let [held, other, end] =
        [Some("held"), Some("other"), None].map(|key| note(key, Some("app"), &[]));
    core.conn()
        .unwrap()
        .execute(
            "UPDATE items SET version = 1 WHERE id IN (?1, ?2)",
            [&held, &other],
        )
        .unwrap();
    let link = |from: &str, to: &str, edge_type: &str| {
        core.create_edge(&crate::model::EdgeDraft {
            from_id: from.into(),
            to_id: to.into(),
            edge_type: edge_type.into(),
            ..Default::default()
        })
        .unwrap()
        .id
    };
    let saved =
        |key: &str, source: Option<&str>| note(Some(key), source, &[("references", &other)]);

    let before = link(&held, &other, "references");
    saved("held", Some("app"));
    let behind = link(&held, &end, "references");
    let another_item = link(&other, &end, "references");
    let another_type = link(&held, &end, "core.related");
    saved("not held", Some("app"));
    let behind_any = link(&end, &other, "references");

    let all = store::queued_writes(&core.conn().unwrap()).unwrap();
    // Every create but the two saves is answered, so each edge is ready.
    let mut answers = all
        .iter()
        .map(|row| {
            let save = row.kind == WriteKind::CreateItem && row.body.get("edges").is_some();
            (
                row.id.clone(),
                (!save && row.kind == WriteKind::CreateItem).then_some(Verdict::Accepted),
            )
        })
        .collect();
    let rows = all.iter().map(|row| (row.id.as_str(), row)).collect();
    let landing = HashMap::new();
    let standing = Standing {
        all: &all,
        rows: &rows,
        answers: &mut answers,
        landing: &landing,
    };
    let found = candidates(&core, Lane::Edges, &standing, Some(&HashSet::new())).unwrap();

    let paged = |id: &String| found.ready.iter().any(|candidate| candidate.row.id == *id);
    assert!(
        [&before, &another_item, &another_type]
            .into_iter()
            .all(paged)
    );
    let deferred: Vec<&String> = found.deferrable.iter().map(|row| &row.id).collect();
    assert_eq!(deferred, [&behind, &behind_any]);
}

/// The edges deferred for the pass after, and the edges the later writes lead,
/// where a note that is no end of any edge is then removed by `remove`.
fn deferred_after(remove: impl FnOnce(&Core, &str)) -> (usize, usize) {
    let server = Scripted::start();
    let (_dir, core, edges) = linking(&server, FLOOR + 5);
    core.create_item(&Draft {
        r#type: "core.note".into(),
        properties: serde_json::json!({ "title": "Parent", "body": "text" })
            .as_object()
            .unwrap()
            .clone(),
        ..Default::default()
    })
    .unwrap();
    let parent = core
        .queue()
        .unwrap()
        .last()
        .and_then(|row| row.item_id.clone())
        .unwrap();
    remove(&core, &parent);
    let all = store::queued_writes(&core.conn().unwrap()).unwrap();
    let mut answers = all
        .iter()
        .map(|row| (row.id.clone(), row.verdict))
        .collect();
    let rows = all.iter().map(|row| (row.id.as_str(), row)).collect();
    let landing = store::pending_landings(&core.conn().unwrap()).unwrap();
    let standing = Standing {
        all: &all,
        rows: &rows,
        answers: &mut answers,
        landing: &landing,
    };
    let led = led(&standing);
    let found = candidates(&core, Lane::Edges, &standing, Some(&led)).unwrap();
    let leading = edges
        .iter()
        .filter(|row| led.contains(row.id.as_str()))
        .count();
    (found.deferrable.len(), leading)
}

/// A delete, or a transition into the bin, of an item that no edge names
/// can still take an end of an edge into the bin, through a cascading
/// edge, so that an edge create queued ahead of it must reach the server
/// before it: none of them is deferred.
#[test]
fn a_later_delete_or_trash_of_any_item_leads_every_edge_create_before_it() {
    // The witness: a later write that neither deletes nor trashes leads none.
    let edges = FLOOR + 5;
    assert_eq!(deferred_after(|_, _| {}), (edges, 0));
    assert_eq!(
        deferred_after(|core, parent| {
            core.transition_item_from(parent, ItemState::Archived, None)
                .unwrap();
        }),
        (edges, 0)
    );
    assert_eq!(
        deferred_after(|core, parent| {
            core.delete_item(parent).unwrap();
        }),
        (0, edges)
    );
    assert_eq!(
        deferred_after(|core, parent| {
            core.transition_item_from(parent, ItemState::Trashed, None)
                .unwrap();
        }),
        (0, edges)
    );
}

/// What `hold_back` does with `total` edges from one host, `ready` of
/// them with both ends answered and an edit queued behind each of those
/// in `edited`: how many it holds for the pass after, and how many it
/// leaves on the walk's side of the pass.
fn held(total: usize, ready: usize, edited: &[usize]) -> (usize, usize) {
    let server = Scripted::start();
    let (_dir, core, edges) = linking(&server, total);
    for at in edited {
        core.update_edge(
            edges[*at].edge_id.as_deref().unwrap(),
            &crate::model::EdgeEdit {
                properties: serde_json::json!({ "note": "x" })
                    .as_object()
                    .unwrap()
                    .clone(),
                base_version: Some(0),
                ..Default::default()
            },
        )
        .unwrap();
    }
    let all = store::queued_writes(&core.conn().unwrap()).unwrap();
    let mut answers: HashMap<String, Option<Verdict>> = all
        .iter()
        .map(|row| (row.id.clone(), row.verdict))
        .collect();
    let creates: Vec<&QueuedWrite> = all
        .iter()
        .filter(|row| row.kind == WriteKind::CreateItem)
        .collect();
    // The host, then the ends of the first `ready` edges.
    for create in creates.iter().take(ready + 1) {
        answers.insert(create.id.clone(), Some(Verdict::Accepted));
    }
    let rows = all.iter().map(|row| (row.id.as_str(), row)).collect();
    let landing = store::pending_landings(&core.conn().unwrap()).unwrap();
    let standing = Standing {
        all: &all,
        rows: &rows,
        answers: &mut answers,
        landing: &landing,
    };
    let led = led(&standing);
    let Found {
        ready: mut waiting,
        deferrable,
    } = candidates(&core, Lane::Edges, &standing, Some(&led)).unwrap();
    assert_eq!(waiting.len(), ready);
    let held = hold_back(Lane::Edges, &mut waiting, &deferrable, &led);
    for edit in edited {
        let edge = edges[*edit].id.as_str();
        assert!(!held.contains(edge), "an edge with an edit behind it");
    }
    (held.len(), waiting.len())
}

/// An edge with a write behind it is never held for the pass after, ready
/// or not, and the rest are held only where they make a page then.
#[test]
fn ready_edges_are_held_back_only_where_nothing_follows_them_and_a_page_forms() {
    // The witness: with no edit behind any, all of them are held.
    assert_eq!(held(FLOOR + 2, 4, &[]), (FLOOR + 2, 0));
    // An edit behind a ready edge keeps that edge on the walk.
    assert_eq!(held(FLOOR + 2, 4, &[0]), (FLOOR + 1, 1));
    // Three of them leave 49 for the pass after, which makes no page.
    assert_eq!(held(FLOOR + 2, 4, &[0, 1, 2]), (0, 4));
    // Few enough that the pass after would send each alone.
    assert_eq!(held(FLOOR - 2, 3, &[]), (0, 3));
    // A page of ready edges goes now, and the few held would not make one.
    assert_eq!(held(FLOOR + 10, FLOOR, &[]), (0, FLOOR));
    // Where they would, they are held.
    assert_eq!(held(2 * FLOOR, FLOOR, &[]), (FLOOR, FLOOR));
}

/// The edges a later write names, by either end or by itself, and not by
/// a sibling link from the same item.
#[test]
fn an_edge_is_led_by_a_later_write_that_names_it_or_an_end_and_not_by_a_sibling() {
    let server = Scripted::start();
    let (_dir, core, edges) = linking(&server, 3);
    let ends: Vec<String> = edges
        .iter()
        .map(|row| row.body["to_id"].as_str().unwrap().to_string())
        .collect();
    let led_after = |core: &Core| -> Vec<bool> {
        let all = store::queued_writes(&core.conn().unwrap()).unwrap();
        let mut answers = all
            .iter()
            .map(|row| (row.id.clone(), row.verdict))
            .collect();
        let rows = all.iter().map(|row| (row.id.as_str(), row)).collect();
        let landing = store::pending_landings(&core.conn().unwrap()).unwrap();
        let led = led(&Standing {
            all: &all,
            rows: &rows,
            answers: &mut answers,
            landing: &landing,
        });
        edges
            .iter()
            .map(|row| led.contains(row.id.as_str()))
            .collect()
    };
    // The witness: each edge names the host, and the later ones do not
    // lead the earlier.
    assert_eq!(led_after(&core), vec![false, false, false]);

    let mut edit = crate::model::Edit {
        base_version: Some(0),
        ..Default::default()
    };
    edit.properties.insert("title".into(), "Renamed".into());
    core.update_item(&ends[1], &edit).unwrap();
    assert_eq!(led_after(&core), vec![false, true, false]);

    // A delete leads every edge queued before it, whichever item it names.
    core.delete_item(&ends[2]).unwrap();
    assert_eq!(led_after(&core), vec![true, true, true]);
}

/// Three files with a tag each, linked from a note, after `then` queues more:
/// which of their creates go on the walk in queue order.
fn files_in_order(then: impl FnOnce(&Core, &[String], &QueuedWrite)) -> Vec<bool> {
    let server = Scripted::start();
    let (dir, core) = creating(&server, 2);
    crate::stop_tests::holding_a_catalog(&core);
    let host = core.queue().unwrap()[0].item_id.clone().unwrap();
    let mut files = Vec::new();
    let mut links = Vec::new();
    for at in 0..3 {
        let path = dir.path().join(format!("file-{at}.txt"));
        std::fs::write(&path, format!("bytes {at}")).unwrap();
        let added = core
            .add_file(&path, &Default::default(), &["alpha".into()])
            .unwrap();
        let file = added.item.item_id.clone().unwrap();
        links.push(
            core.create_edge(&crate::model::EdgeDraft {
                from_id: host.clone(),
                to_id: file.clone(),
                edge_type: "references".into(),
                ..Default::default()
            })
            .unwrap(),
        );
        files.push(file);
    }
    then(&core, &files, &links[1]);
    let all = store::queued_writes(&core.conn().unwrap()).unwrap();
    let mut answers = all
        .iter()
        .map(|row| (row.id.clone(), row.verdict))
        .collect();
    let rows = all.iter().map(|row| (row.id.as_str(), row)).collect();
    let landing = store::pending_landings(&core.conn().unwrap()).unwrap();
    let in_order = sent_in_order(&Standing {
        all: &all,
        rows: &rows,
        answers: &mut answers,
        landing: &landing,
    });
    all.iter()
        .filter(|row| {
            row.kind == WriteKind::CreateItem
                && row
                    .item_id
                    .as_ref()
                    .is_some_and(|item| files.contains(item))
        })
        .map(|row| in_order.contains(row.id.as_str()))
        .collect()
}

fn renamed() -> crate::model::Edit {
    let mut edit = crate::model::Edit {
        base_version: Some(0),
        ..Default::default()
    };
    edit.properties.insert("title".into(), "Renamed".into());
    edit
}

/// Takes the three files' links out of the queue, which name the files.
fn unlinked(core: &Core) {
    core.conn()
        .unwrap()
        .execute("DELETE FROM queue WHERE kind = 'create_edge'", [])
        .unwrap();
}

#[test]
fn a_create_waits_for_its_upload_with_the_tags_and_links_behind_it() {
    let another = |core: &Core| core.queue().unwrap()[1].item_id.clone().unwrap();
    assert_eq!(files_in_order(|_, _, _| {}), [false; 3]);
    // A link that a later write names, or a delete follows, keeps its place.
    assert_eq!(
        files_in_order(|core, _, link| {
            core.delete_edge(link.edge_id.as_deref().unwrap()).unwrap();
        }),
        [false, true, false]
    );
    assert_eq!(
        files_in_order(|core, _, _| {
            core.delete_item(&another(core)).unwrap();
        }),
        [true; 3]
    );
}

#[test]
fn a_create_stays_ahead_of_a_later_create_that_replaces_the_links_to_it() {
    let after = |edge_type: &str, source_id: Option<&str>| {
        files_in_order(|core, _, _| {
            let end = core.queue().unwrap()[1].item_id.clone().unwrap();
            core.create_item(&Draft {
                r#type: "core.note".into(),
                source: source_id.map(|_| "test".into()),
                source_id: source_id.map(str::to_string),
                edges: [(edge_type.into(), vec![end])].into(),
                ..Default::default()
            })
            .unwrap();
        })
    };
    // The files' links are of the type `references`.
    assert_eq!(after("references", Some("key")), [true; 3]);
    assert_eq!(after("about", Some("key")), [false; 3]);
    assert_eq!(after("references", None), [false; 3]);
}

#[test]
fn a_create_stays_ahead_of_an_edit_and_of_an_item_made_with_a_link_to_it() {
    assert_eq!(
        files_in_order(|core, files, _| {
            unlinked(core);
            core.update_item(&files[1], &renamed()).unwrap();
        }),
        [false, true, false]
    );
    assert_eq!(
        files_in_order(|core, files, _| {
            unlinked(core);
            core.create_item(&Draft {
                r#type: "core.note".into(),
                edges: [("references".into(), vec![files[1].clone()])].into(),
                ..Default::default()
            })
            .unwrap();
        }),
        [false, true, false]
    );
}

/// The write waits on the create itself, or on a tag that waits on it.
#[test]
fn a_create_stays_ahead_of_every_kind_of_write_that_waits_on_it_but_a_tag_or_a_free_edge() {
    for kind in WriteKind::ALL {
        for behind_a_tag in [false, true] {
            let in_order = files_in_order(|core, files, _| {
                unlinked(core);
                let all = core.queue().unwrap();
                let create = all
                    .iter()
                    .find(|row| {
                        row.kind == WriteKind::CreateItem && row.item_id.as_ref() == Some(&files[1])
                    })
                    .unwrap();
                let other = all[1].item_id.as_deref().unwrap();
                let tag = core.add_tag(other, "beta").unwrap();
                let write = core.add_tag(other, "gamma").unwrap();
                let waits = |id: &str, on: &str, kind: WriteKind| {
                    core.conn()
                        .unwrap()
                        .execute(
                            "UPDATE queue SET kind = ?2, depends_on = json_array(?3) WHERE id = ?1",
                            [id, kind.as_str(), on],
                        )
                        .unwrap();
                };
                if behind_a_tag {
                    waits(&tag.id, &create.id, WriteKind::AddTag);
                    waits(&write.id, &tag.id, kind);
                } else {
                    waits(&write.id, &create.id, kind);
                }
            });
            let held = matches!(kind, WriteKind::AddTag | WriteKind::CreateEdge);
            assert_eq!(
                in_order,
                [false, !held, false],
                "{kind:?}, behind a tag: {behind_a_tag}"
            );
        }
    }
}

#[test]
fn a_create_stays_ahead_of_a_later_write_that_names_its_item_and_does_not_wait_for_it() {
    let tagged = |depends: bool| {
        files_in_order(|core, files, _| {
            unlinked(core);
            let tag = core.add_tag(&files[1], "beta").unwrap();
            if !depends {
                core.conn()
                    .unwrap()
                    .execute(
                        "UPDATE queue SET depends_on = '[]' WHERE id = ?1",
                        [&tag.id],
                    )
                    .unwrap();
            }
        })
    };
    // The witness: the same tag, waiting for the create.
    assert_eq!(tagged(true), [false; 3]);
    assert_eq!(tagged(false), [false, true, false]);
}

/// A read of the three edges from one host, whose first page of edges
/// holds the first and names a cursor, with `listing` the answers to the
/// reads of the rest.
struct Listed {
    held: Result<Held>,
    edges: Vec<QueuedWrite>,
    /// The requests for the listing the read sent.
    asked: usize,
    context: reach::Context,
    before: HashMap<String, Option<store::Stamp>>,
    _core: Core,
    _dir: tempfile::TempDir,
}

impl Listed {
    fn finds(&self, at: usize) -> bool {
        let held = self.held.as_ref().unwrap();
        found(
            Lane::Edges,
            &self.edges[at],
            held,
            &self.context,
            &self.before,
        )
        .is_some()
    }
}

/// The host that serves the listing of `edges`.
fn host_of(server: &Scripted, edges: &[QueuedWrite]) -> String {
    let host = edges[0].body["from_id"].as_str().unwrap().to_string();
    server.on(
        "/items/bulk-get",
        vec![scripted::certified(scripted::json(
            200,
            &serde_json::json!({
                "data": [item_json(&host, serde_json::json!({
                    "references": { "data": [edge_json(&edges[0])], "next_cursor": "p0" }
                }))],
                "metadata": [{ "item_id": host, "tags": [] }],
                "listed": [true],
            })
            .to_string(),
        ))],
    );
    host
}

fn read_listing(listing: impl FnOnce(&[QueuedWrite]) -> Vec<scripted::Answer>) -> Listed {
    let server = Scripted::start();
    let (dir, core, edges) = linking(&server, 3);
    let host = host_of(&server, &edges);
    server.on(&format!("/items/{host}/edges"), listing(&edges));
    let rows: Vec<&QueuedWrite> = edges.iter().collect();
    let (context, before) = capture(&core, &ReachChange::default(), Lane::Edges, &rows).unwrap();
    let held = read(&core, &AtomicBool::new(false), &context, Lane::Edges, &rows);
    let asked = server.seen(&format!("/items/{host}/edges")).len();
    Listed {
        held,
        edges,
        asked,
        context,
        before,
        _core: core,
        _dir: dir,
    }
}

fn listing_page(at: usize, data: Vec<serde_json::Value>) -> scripted::Answer {
    scripted::certified(scripted::json(
        200,
        &serde_json::json!({ "data": data, "next_cursor": format!("p{at}") }).to_string(),
    ))
}

#[test]
fn a_stop_ends_the_read_of_a_listing_while_a_page_of_it_waits() {
    let server = Scripted::start();
    let (_dir, core, edges) = linking(&server, 3);
    let host = host_of(&server, &edges);
    let listing = format!("/items/{host}/edges");
    server.on(
        &listing,
        vec![scripted::Answer::WaitFor {
            ready: std::sync::Arc::new(AtomicBool::new(false)),
            answer: Box::new(listing_page(1, vec![edge_json(&edges[1])])),
        }],
    );
    let rows: Vec<&QueuedWrite> = edges.iter().collect();
    let (context, _) = capture(&core, &ReachChange::default(), Lane::Edges, &rows).unwrap();
    let stop = AtomicBool::new(false);
    let ended = std::thread::scope(|scope| {
        scope.spawn(|| {
            server.wait_for(&listing, 1, std::time::Duration::from_secs(2));
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        read(&core, &stop, &context, Lane::Edges, &rows)
    });
    assert_eq!(ended.err(), Some(CoreError::Canceled));
}

/// A listing that never ends is read for `LISTING_PAGES` pages, and an
/// edge past them is left to the walk, to be sent alone and answered as
/// the repeat it is.
#[test]
fn a_listing_is_read_for_twenty_pages_and_an_edge_past_them_is_left_to_the_walk() {
    let read = read_listing(|edges| {
        (1..=LISTING_PAGES + 5)
            .map(|at| {
                let data = match at {
                    LISTING_PAGES => vec![edge_json(&edges[1])],
                    _ if at == LISTING_PAGES + 1 => vec![edge_json(&edges[2])],
                    _ => Vec::new(),
                };
                listing_page(at, data)
            })
            .collect()
    });

    assert!(read.held.is_ok());
    assert_eq!(read.asked, LISTING_PAGES);
    // The witness: the edge on the last page read is found.
    assert!(read.finds(0) && read.finds(1));
    assert!(!read.finds(2));
}

/// A refused listing is no failure of the drain: the edge it did not
/// bring is left to the walk.
#[test]
fn a_listing_the_server_refuses_leaves_the_edges_it_did_not_bring_to_the_walk() {
    let refused = read_listing(|_| {
        vec![scripted::certified(scripted::refusal(
            404,
            "item_not_found",
        ))]
    });
    assert!(refused.held.is_ok(), "{:?}", refused.held.as_ref().err());
    assert_eq!(refused.asked, 1);
    assert!(refused.finds(0));
    assert!(!refused.finds(1) && !refused.finds(2));

    // The witness: the same listing, answered, brings them.
    let answered = read_listing(|edges| {
        vec![listing_page(
            1,
            vec![edge_json(&edges[1]), edge_json(&edges[2])],
        )]
    });
    assert!(answered.finds(1) && answered.finds(2));

    // An environmental failure is the drain's own.
    let failing =
        read_listing(|_| vec![scripted::certified(scripted::refusal(503, "unavailable"))]);
    assert!(failing.held.is_err());
}

#[test]
fn a_write_given_a_new_key_is_flushed_again_before_it_is_sent() {
    let server = Scripted::start();
    let (_dir, core) = creating(&server, 1);
    server.on("/items", vec![scripted::refusal(500, "internal")]);
    let flushes = std::rc::Rc::new(std::cell::Cell::new(0));
    let counted = flushes.clone();
    crate::drain::TEST_AFTER_FLUSH.set(Some(Box::new(move || counted.set(counted.get() + 1))));
    for expected in [1, 1] {
        core.drain().unwrap();
        assert_eq!(flushes.get(), expected);
    }
    let write = core.queue().unwrap().remove(0);
    crate::row_writes::spend_key(&core.conn().unwrap(), &write.id).unwrap();
    core.drain().unwrap();
    assert_eq!(flushes.get(), 2);
    let sent = server.seen("/items");
    assert_eq!(sent.len(), 3);
    assert_ne!(sent[1].idempotency_key, sent[2].idempotency_key);
}
