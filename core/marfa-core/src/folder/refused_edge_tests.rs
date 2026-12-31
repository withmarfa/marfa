use std::path::Path;

use serde_json::{Value, json};

use super::test_support::{rendered, watched_notes_in};
use super::*;
use crate::model::{QueuedWrite, Verdict, WriteKind};
use crate::store::{self, Answered};
use marfa_rules::catalog::End;

const ONE_TO_ONE: &str = "supersedes";
const CONSTRAINT: &str = "edge_constraint_violation";

struct Fixture {
    dir: test_support::ScannedDir,
    folder: Folder,
    source: String,
    target: String,
    _server: crate::scripted::Scripted,
}

fn fixture() -> Fixture {
    fixture_in(json!({ "query": {} }))
}

fn fixture_in(settings: Value) -> Fixture {
    let (dir, folder, server, _passes) = watched_notes_in(settings, &["a.md", "t.md"]);
    let source = item_of(&folder, "a.md");
    let target = item_of(&folder, "t.md");
    Fixture {
        dir,
        folder,
        source,
        target,
        _server: server,
    }
}

fn item_of(folder: &Folder, path: &str) -> String {
    state::bound_at(&folder.core.conn().unwrap(), path)
        .unwrap()
        .unwrap()
        .item_id
}

fn lined(dir: &Path, folder: &Folder, name: &str, target: &str, body: &str) {
    let path = dir.join(name);
    let text = std::fs::read_to_string(&path).unwrap();
    let rest = text
        .strip_prefix("---\n")
        .unwrap_or_else(|| panic!("{name} has no frontmatter: {text}"));
    let end = rest.find("\n---\n").unwrap();
    let frontmatter: String = rest[..=end]
        .split_inclusive('\n')
        .filter(|line| !line.starts_with("supersedes:"))
        .collect();
    std::fs::write(
        &path,
        format!("---\nsupersedes: \"[[{target}]]\"\n{frontmatter}---\n{body}\n"),
    )
    .unwrap();
    folder.scan().unwrap();
}

fn waiting_create(folder: &Folder) -> QueuedWrite {
    let waiting = store::read_writes(
        &folder.core.conn().unwrap(),
        "WHERE verdict IS NULL AND kind = 'create_edge'",
        [],
    )
    .unwrap();
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    waiting.into_iter().next().unwrap()
}

fn answered(folder: &Folder, refuse: bool) {
    let conn = folder.core.conn().unwrap();
    for row in store::read_writes(&conn, "WHERE verdict IS NULL", []).unwrap() {
        store::mark_sent(&conn, &row.id).unwrap();
        if refuse && row.kind == WriteKind::CreateEdge {
            let answer = format!(r#"{{"error":{{"code":"{CONSTRAINT}","message":"one-to-one"}}}}"#);
            store::record_refusal(&conn, &row, CONSTRAINT, Some(&answer), false).unwrap();
        } else {
            store::record_verdict(
                &conn,
                &row.id,
                &Answered {
                    verdict: Verdict::Accepted,
                    reason: None,
                    answer: None,
                    conflicted_copy_id: None,
                },
            )
            .unwrap();
        }
    }
}

fn seeded(fixture: &Fixture, id: &str, edge_type: &str, properties: Value) -> String {
    seeded_at(fixture, id, "1", "refused", edge_type, properties)
}

fn seeded_at(
    fixture: &Fixture,
    id: &str,
    sent: &str,
    verdict: &str,
    edge_type: &str,
    properties: Value,
) -> String {
    let edge = format!("{id}-edge");
    let payload = json!({
        "id": edge,
        "from_id": fixture.source,
        "to_id": fixture.target,
        "edge_type": edge_type,
        "properties": properties,
    });
    fixture
        .folder
        .core
        .conn()
        .unwrap()
        .execute(
            "INSERT INTO queue (id, kind, item_id, to_id, edge_id, idempotency_key, payload,
                                sent, verdict, reason, answer, queued_at, answered_at)
             VALUES (?1, 'create_edge', ?2, ?3, ?4, ?1, ?5, ?6, ?7, ?8, '{}',
                     '2026-01-01T00:00:00Z', '2026-01-01T00:00:01Z')",
            rusqlite::params![
                id,
                fixture.source,
                fixture.target,
                edge,
                payload.to_string(),
                sent,
                verdict,
                match verdict {
                    "refused" => Some(CONSTRAINT),
                    "blocked" => Some("conflict_unresolved"),
                    _ => None,
                },
            ],
        )
        .unwrap();
    id.to_string()
}

fn held(fixture: &Fixture, id: &str, edge_type: &str, properties: Value) {
    let mut edge = store::testing::wire_edge(id, &fixture.source, &fixture.target, edge_type);
    edge.properties = properties.as_object().cloned().unwrap_or_default();
    store::put_server_edge(&fixture.folder.core.conn().unwrap(), &edge).unwrap();
}

fn ids(folder: &Folder) -> Vec<String> {
    folder
        .core
        .queue()
        .unwrap()
        .into_iter()
        .map(|row| row.id)
        .collect()
}

fn in_queue(folder: &Folder, id: &str) -> bool {
    ids(folder).iter().any(|held| held == id)
}

fn edges_of(folder: &Folder) -> Vec<(String, String, String, String, i64, String)> {
    let conn = folder.core.conn().unwrap();
    let mut statement = conn
        .prepare("SELECT id, from_id, to_id, edge_type, version, properties FROM edges ORDER BY id")
        .unwrap();
    statement
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn file_status(folder: &Folder, path: &str) -> FileStatus {
    folder
        .status()
        .unwrap()
        .files
        .into_iter()
        .find(|file| file.path == path)
        .unwrap_or_else(|| panic!("no status for {path}"))
}

fn execute(folder: &Folder, sql: &str, values: impl rusqlite::Params) {
    folder.core.conn().unwrap().execute(sql, values).unwrap();
}

fn flag_line(folder: &Folder, path: &str, change: state::Change) {
    let conn = folder.core.conn().unwrap();
    let mut bound = state::bound_at(&conn, path).unwrap().unwrap();
    bound.writes.refused.push(state::Refused {
        write: None,
        code: None,
        fields: Default::default(),
        change,
        save: 1,
        reason: format!("{CONSTRAINT}: one-to-one"),
        after: None,
    });
    state::bind(&conn, &bound).unwrap();
}

fn unflag(folder: &Folder, path: &str) {
    let conn = folder.core.conn().unwrap();
    let mut bound = state::bound_at(&conn, path).unwrap().unwrap();
    bound.writes.refused.clear();
    bound.writes.landing = None;
    state::bind(&conn, &bound).unwrap();
}

#[test]
fn a_refused_edge_create_leaves_at_the_drain_after_the_server_holds_its_edge() {
    let fixture = fixture();
    let (dir, folder) = (fixture.dir.path(), &fixture.folder);
    lined(dir, folder, "a.md", &fixture.target, "first");
    let refused = waiting_create(folder).id;
    answered(folder, true);
    folder.drain().unwrap();
    assert_eq!(file_status(folder, "a.md").flag, Some("refused"));

    lined(dir, folder, "a.md", &fixture.target, "second");
    let taken = waiting_create(folder);
    answered(folder, false);
    held(
        &fixture,
        taken.edge_id.as_deref().unwrap(),
        ONE_TO_ONE,
        json!({}),
    );
    folder.drain().unwrap();
    assert!(
        in_queue(folder, &refused),
        "the witness: it stays while the file's flag was on as the drain began"
    );
    let file = file_status(folder, "a.md");
    assert_eq!((file.status, file.flag), ("in_step", None));

    let status = folder.status().unwrap();
    let edges = edges_of(folder);
    assert_eq!(
        edges.iter().filter(|edge| edge.3 == ONE_TO_ONE).count(),
        1,
        "{edges:?}"
    );
    let conn = folder.core.conn().unwrap();
    let copy = (
        store::copy_revision(&conn).unwrap(),
        store::last_change(&conn, store::Changes::Items).unwrap(),
        store::last_change(&conn, store::Changes::Edges).unwrap(),
    );
    drop(conn);
    let text = std::fs::read_to_string(dir.join("a.md")).unwrap();
    rendered();

    folder.drain().unwrap();

    assert_eq!(ids(folder), Vec::<String>::new());
    assert_eq!(folder.status().unwrap(), status);
    assert_eq!(edges_of(folder), edges);
    let conn = folder.core.conn().unwrap();
    assert_eq!(
        (
            store::copy_revision(&conn).unwrap(),
            store::last_change(&conn, store::Changes::Items).unwrap(),
            store::last_change(&conn, store::Changes::Edges).unwrap(),
        ),
        copy
    );
    drop(conn);
    assert_eq!(rendered(), 0);
    assert_eq!(std::fs::read_to_string(dir.join("a.md")).unwrap(), text);
}

#[test]
fn identical_refused_creates_of_an_edge_held_under_another_id_all_go() {
    let fixture = fixture();
    for id in ["first", "second", "third"] {
        seeded(&fixture, id, ONE_TO_ONE, json!({}));
    }
    held(&fixture, "from-elsewhere", ONE_TO_ONE, json!({}));
    let status = fixture.folder.status().unwrap();
    let edges = edges_of(&fixture.folder);

    fixture.folder.drain().unwrap();

    assert_eq!(ids(&fixture.folder), Vec::<String>::new());
    assert_eq!(fixture.folder.status().unwrap(), status);
    assert_eq!(edges_of(&fixture.folder), edges);
}

#[test]
fn a_refused_create_of_an_edge_the_copy_does_not_hold_stays_until_it_is_discarded() {
    let fixture = fixture();
    let folder = &fixture.folder;
    let refused = seeded(&fixture, "refused", ONE_TO_ONE, json!({}));
    let mut other_target =
        store::testing::wire_edge("other-target", &fixture.source, "elsewhere", ONE_TO_ONE);
    store::put_server_edge(&folder.core.conn().unwrap(), &other_target).unwrap();
    other_target.id = "other-source".into();
    other_target.from_id = "elsewhere".into();
    other_target.to_id = fixture.target.clone();
    store::put_server_edge(&folder.core.conn().unwrap(), &other_target).unwrap();
    held(&fixture, "other-type", "references", json!({}));

    folder.drain().unwrap();
    folder.drain().unwrap();
    assert!(in_queue(folder, &refused));

    assert!(store::discard(&folder.core.conn().unwrap(), &refused).unwrap());
    assert!(!in_queue(folder, &refused));
}

#[test]
fn a_refused_write_of_another_kind_stays_though_the_edge_is_held() {
    let fixture = fixture();
    let folder = &fixture.folder;
    held(&fixture, "edge", ONE_TO_ONE, json!({}));
    // The witness: a refused create beside them goes.
    let create = seeded(&fixture, "create", ONE_TO_ONE, json!({}));
    let conn = folder.core.conn().unwrap();
    conn.execute(
        "INSERT INTO queue (id, kind, item_id, to_id, edge_id, idempotency_key, payload,
                            sent, verdict, reason, answer, queued_at, answered_at)
         VALUES ('moved', 'update_edge', ?1, ?2, 'edge', 'moved', ?4,
                 1, 'refused', ?3, '{}', '2026-01-01T00:00:00Z', '2026-01-01T00:00:01Z')",
        [
            &fixture.source,
            &fixture.target,
            &CONSTRAINT.to_string(),
            &json!({
                "id": "edge",
                "from_id": fixture.source,
                "to_id": fixture.target,
                "edge_type": ONE_TO_ONE,
                "properties": {},
            })
            .to_string(),
        ],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO queue (id, kind, item_id, idempotency_key, payload,
                            sent, verdict, reason, answer, queued_at, answered_at)
         VALUES ('edited', 'update_item', ?1, 'edited', '{\"properties\":{\"body\":\"words\"}}',
                 1, 'refused', 'validation_error', '{}', '2026-01-01T00:00:00Z', '2026-01-01T00:00:01Z')",
        [&fixture.source],
    )
    .unwrap();
    drop(conn);

    folder.drain().unwrap();

    assert!(!in_queue(folder, &create));
    assert_eq!(ids(folder), ["moved", "edited"]);
}

#[test]
fn a_refused_create_another_write_is_tied_to_stays_until_that_write_has_gone() {
    let fixture = fixture();
    let folder = &fixture.folder;
    held(&fixture, "edge", ONE_TO_ONE, json!({}));
    let depended = seeded(&fixture, "depended", ONE_TO_ONE, json!({}));
    let followed = seeded(&fixture, "followed", ONE_TO_ONE, json!({}));
    for (id, column, value) in [
        ("depends", "depends_on", format!(r#"["{depended}"]"#)),
        ("follows", "follows", followed.clone()),
    ] {
        execute(
            folder,
            &format!(
                "INSERT INTO queue (id, kind, item_id, idempotency_key, payload, {column},
                                    sent, verdict, reason, answer, queued_at, answered_at)
                 VALUES (?1, 'update_item', ?2, ?1, '{{\"properties\":{{\"body\":\"words\"}}}}', ?3,
                         1, 'refused', 'validation_error', '{{}}',
                         '2026-01-01T00:00:00Z', '2026-01-01T00:00:01Z')"
            ),
            [id, &fixture.source, &value],
        );
    }

    folder.drain().unwrap();
    assert!(in_queue(folder, &depended));
    assert!(in_queue(folder, &followed));

    execute(folder, "DELETE FROM queue WHERE id = 'depends'", []);
    execute(folder, "DELETE FROM queue WHERE id = 'follows'", []);
    folder.drain().unwrap();
    assert!(!in_queue(folder, &depended));
    assert!(!in_queue(folder, &followed));
}

#[test]
fn a_refused_create_a_files_record_still_waits_on_stays() {
    let fixture = fixture();
    let (dir, folder) = (fixture.dir.path(), &fixture.folder);
    lined(dir, folder, "a.md", &fixture.target, "first");
    let refused = waiting_create(folder).id;
    answered(folder, true);
    held(&fixture, "edge", ONE_TO_ONE, json!({}));

    folder.clear_answered().unwrap();
    assert!(in_queue(folder, &refused));
    let bound = state::bound_at(&folder.core.conn().unwrap(), "a.md")
        .unwrap()
        .unwrap();
    assert!(
        bound
            .writes
            .queued
            .iter()
            .any(|queued| queued.id == refused),
        "{:?}",
        bound.writes
    );
}

#[test]
fn a_refused_create_a_files_flag_shows_stays_with_its_reason() {
    let fixture = fixture();
    let folder = &fixture.folder;
    let line = |end, other: &str| state::Line {
        edge_type: ONE_TO_ONE.into(),
        end,
        other: other.into(),
    };
    let on_source = line(End::From, &fixture.target);
    let on_target = line(End::To, &fixture.source);
    held(&fixture, "edge", ONE_TO_ONE, json!({}));

    let shown_by = [
        (
            "a.md",
            state::Change::Edge {
                line: on_source.clone(),
                shown: true,
            },
        ),
        (
            "t.md",
            state::Change::Edge {
                line: on_target.clone(),
                shown: true,
            },
        ),
        (
            "a.md",
            state::Change::DefaultEdge {
                line: on_source.clone(),
                file: false,
            },
        ),
    ];
    for (n, (path, change)) in shown_by.into_iter().enumerate() {
        let refused = seeded(&fixture, &format!("refused-{n}"), ONE_TO_ONE, json!({}));
        flag_line(folder, path, change);
        let before = folder.status().unwrap();

        folder.drain().unwrap();
        assert!(in_queue(folder, &refused), "shown on {path}");
        assert_eq!(folder.status().unwrap(), before);

        unflag(folder, path);
        folder.drain().unwrap();
        assert!(!in_queue(folder, &refused), "no flag on {path} shows it");
    }

    let refused = seeded(&fixture, "refused", ONE_TO_ONE, json!({}));
    flag_line(
        folder,
        "a.md",
        state::Change::Edge {
            line: line(End::From, "elsewhere"),
            shown: true,
        },
    );
    flag_line(
        folder,
        "a.md",
        state::Change::Edge {
            line: state::Line {
                edge_type: "references".into(),
                end: End::From,
                other: fixture.target.clone(),
            },
            shown: true,
        },
    );
    folder.drain().unwrap();
    assert!(!in_queue(folder, &refused));

    let refused = seeded(&fixture, "behind-landing", ONE_TO_ONE, json!({}));
    {
        let conn = folder.core.conn().unwrap();
        let mut bound = state::bound_at(&conn, "a.md").unwrap().unwrap();
        bound.writes.refused.clear();
        let mut before = bound.clone();
        before.writes.refused.push(state::Refused {
            write: None,
            code: None,
            fields: Default::default(),
            change: state::Change::Edge {
                line: on_source,
                shown: true,
            },
            save: 1,
            reason: CONSTRAINT.into(),
            after: None,
        });
        bound.writes.landing = Some(state::Landing {
            before: Some(Box::new(before)),
        });
        state::bind(&conn, &bound).unwrap();
    }
    folder.clear_answered().unwrap();
    assert!(in_queue(folder, &refused));
}

#[test]
fn only_an_edge_the_server_gave_the_copy_proves_a_refused_create_satisfied() {
    let fixture = fixture();
    let folder = &fixture.folder;

    let refused = seeded(&fixture, "refused", ONE_TO_ONE, json!({}));
    let mut local =
        store::testing::wire_edge("local", &fixture.source, &fixture.target, ONE_TO_ONE);
    local.version = 0;
    store::upsert_edge(&folder.core.conn().unwrap(), &local).unwrap();
    folder.drain().unwrap();
    assert!(in_queue(folder, &refused), "a row of version 0");

    let dead = seeded_at(&fixture, "dead", "1", "dead", ONE_TO_ONE, json!({}));
    execute(
        folder,
        "UPDATE queue SET edge_id = 'local' WHERE id = ?1",
        [&dead],
    );
    folder.drain().unwrap();
    assert!(in_queue(folder, &refused), "a create set aside");
    assert!(in_queue(folder, &dead));
    execute(folder, "DELETE FROM queue WHERE id = ?1", [&dead]);
    execute(folder, "DELETE FROM edges WHERE id = 'local'", []);

    let mut moved = store::testing::wire_edge("moved", &fixture.source, "elsewhere", ONE_TO_ONE);
    moved.version = 3;
    store::put_server_edge(&folder.core.conn().unwrap(), &moved).unwrap();
    execute(
        folder,
        "UPDATE edges SET to_id = ?1 WHERE id = 'moved'",
        [&fixture.target],
    );
    execute(
        folder,
        "INSERT INTO queue (id, kind, item_id, to_id, edge_id, idempotency_key, payload,
                            verdict, reason, queued_at, base_version)
         VALUES ('move', 'update_edge', ?1, ?2, 'moved', 'move', '{}', 'blocked', 'conflict_unresolved',
                 '2026-01-01T00:00:00Z', 3)",
        [&fixture.source, &fixture.target],
    );
    folder.clear_answered().unwrap();
    assert!(in_queue(folder, &refused), "a waiting move's edge");
    execute(folder, "DELETE FROM queue WHERE id = 'move'", []);
    execute(folder, "DELETE FROM edges WHERE id = 'moved'", []);

    held(&fixture, "edge", ONE_TO_ONE, json!({}));
    execute(
        folder,
        "INSERT INTO read_backs (subject, id) VALUES ('edge', 'edge')",
        [],
    );
    folder.clear_answered().unwrap();
    assert!(in_queue(folder, &refused), "an edge with a read owed");

    // The witness: with all of that gone, the server's edge proves it.
    execute(folder, "DELETE FROM read_backs", []);
    folder.clear_answered().unwrap();
    assert!(!in_queue(folder, &refused));
}

#[test]
fn a_refused_create_carrying_what_the_held_edge_lacks_stays() {
    let fixture = fixture();
    let folder = &fixture.folder;
    held(
        &fixture,
        "edge",
        ONE_TO_ONE,
        json!({ "note": "held", "weight": 2 }),
    );
    let lacked = seeded(&fixture, "lacked", ONE_TO_ONE, json!({ "other": "words" }));
    let differs = seeded(
        &fixture,
        "differs",
        ONE_TO_ONE,
        json!({ "note": "refused" }),
    );
    let carried = seeded(&fixture, "carried", ONE_TO_ONE, json!({ "note": "held" }));
    let empty = seeded(&fixture, "empty", ONE_TO_ONE, json!({}));

    folder.drain().unwrap();

    assert!(in_queue(folder, &lacked));
    assert!(in_queue(folder, &differs));
    assert!(!in_queue(folder, &carried), "the held edge carries it");
    assert!(!in_queue(folder, &empty), "the held edge carries it");
}

#[test]
fn a_refused_placement_stays_for_the_folder_to_settle() {
    let fixture = fixture();
    let folder = &fixture.folder;
    held(&fixture, "placed", placement::PLACEMENT_EDGE, json!({}));
    let refused = seeded(&fixture, "refused", placement::PLACEMENT_EDGE, json!({}));
    folder.clear_answered().unwrap();
    assert!(in_queue(folder, &refused));
}

#[test]
fn a_refused_create_with_a_read_or_a_receipt_owed_stays() {
    let fixture = fixture();
    let folder = &fixture.folder;
    held(&fixture, "edge", ONE_TO_ONE, json!({}));
    let read = seeded(&fixture, "read", ONE_TO_ONE, json!({}));
    execute(
        folder,
        "INSERT INTO read_backs (subject, id) VALUES ('edge', 'read-edge')",
        [],
    );
    let receipt = seeded(&fixture, "receipt", ONE_TO_ONE, json!({}));
    store::meta_set(
        &folder.core.conn().unwrap(),
        "receipt_pending/receipt",
        "edge",
    )
    .unwrap();
    let unsent = seeded_at(&fixture, "unsent", "0", "refused", ONE_TO_ONE, json!({}));
    // The witness: one with none of those goes.
    let plain = seeded(&fixture, "plain", ONE_TO_ONE, json!({}));

    folder.clear_answered().unwrap();

    assert!(in_queue(folder, &read));
    assert!(in_queue(folder, &receipt));
    assert!(in_queue(folder, &unsent));
    assert!(!in_queue(folder, &plain));
}

#[test]
fn a_body_reads_its_links_refusal_before_the_create_goes() {
    let fixture = fixture();
    let folder = &fixture.folder;
    held(&fixture, "edge", ONE_TO_ONE, json!({}));
    let linked = seeded(&fixture, "linked", ONE_TO_ONE, json!({}));
    execute(
        folder,
        "INSERT INTO body_edges (write_id, item_id, kind, other_id)
         VALUES ('linked', ?1, 'link', ?2)",
        [&fixture.source, &fixture.target],
    );

    folder.clear_answered().unwrap();

    assert!(!in_queue(folder, &linked));
    let waiting: i64 = folder
        .core
        .conn()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM body_edges", [], |row| row.get(0))
        .unwrap();
    assert_eq!(waiting, 0);
}

#[test]
fn a_refused_create_whose_payload_names_no_edge_stays_and_stops_no_drain() {
    let fixture = fixture();
    let folder = &fixture.folder;
    held(&fixture, "edge", ONE_TO_ONE, json!({}));
    let damaged = seeded(&fixture, "damaged", ONE_TO_ONE, json!({}));
    execute(
        folder,
        "UPDATE queue SET payload = '{}' WHERE id = ?1",
        [&damaged],
    );
    let plain = seeded(&fixture, "plain", ONE_TO_ONE, json!({}));

    folder.drain().unwrap();

    assert!(in_queue(folder, &damaged));
    assert!(!in_queue(folder, &plain));
}

#[test]
fn the_queue_holds_one_refused_create_of_a_line_however_often_the_file_is_saved() {
    let fixture = fixture();
    let (dir, folder) = (fixture.dir.path(), &fixture.folder);
    let mut each = Vec::new();
    for edit in 0..4 {
        lined(
            dir,
            folder,
            "a.md",
            &fixture.target,
            &format!("edit {edit}"),
        );
        each.push(waiting_create(folder).id);
        answered(folder, true);
        folder.drain().unwrap();
    }
    each.dedup();
    assert_eq!(
        each.len(),
        4,
        "the witness: each save queued its own create"
    );
    let left: Vec<String> = store::read_writes(
        &folder.core.conn().unwrap(),
        "WHERE kind = 'create_edge'",
        [],
    )
    .unwrap()
    .into_iter()
    .map(|row| row.id)
    .collect();
    assert_eq!(left, [each[3].clone()]);
    let held = state::bound_at(&folder.core.conn().unwrap(), "a.md")
        .unwrap()
        .unwrap();
    assert_eq!(
        held.writes.refused.len(),
        1,
        "the file's record names the line once: {:?}",
        held.writes.refused
    );
    let file = file_status(folder, "a.md");
    assert_eq!(file.flag, Some("refused"));
    assert!(
        file.reason
            .as_deref()
            .is_some_and(|why| why.contains(CONSTRAINT)),
        "{file:?}"
    );
}

#[test]
fn an_older_refused_create_goes_when_the_same_create_is_queued_and_the_flag_keeps_its_reason() {
    let fixture = fixture();
    let (dir, folder) = (fixture.dir.path(), &fixture.folder);
    lined(dir, folder, "a.md", &fixture.target, "first");
    let older = waiting_create(folder).id;
    answered(folder, true);
    folder.drain().unwrap();
    let flagged = file_status(folder, "a.md");
    assert_eq!(flagged.flag, Some("refused"));

    lined(dir, folder, "a.md", &fixture.target, "second");
    let newer = waiting_create(folder).id;
    assert!(in_queue(folder, &older), "the witness: both are queued");

    folder.clear_answered().unwrap();

    assert!(!in_queue(folder, &older));
    assert!(in_queue(folder, &newer));
    assert_eq!(file_status(folder, "a.md").reason, flagged.reason);
}

#[test]
fn an_older_refused_create_stays_where_a_later_one_does_not_carry_it() {
    let fixture = fixture();
    let folder = &fixture.folder;
    let lacks = seeded(&fixture, "lacks", ONE_TO_ONE, json!({ "gone": "words" }));
    let changes = seeded(&fixture, "changes", ONE_TO_ONE, json!({ "note": "before" }));
    let carried = seeded(&fixture, "carried", ONE_TO_ONE, json!({ "note": "after" }));
    let other_type = seeded(&fixture, "other-type", "references", json!({}));
    let later = seeded(
        &fixture,
        "later",
        ONE_TO_ONE,
        json!({ "note": "after", "more": 1 }),
    );

    folder.clear_answered().unwrap();

    assert!(in_queue(folder, &lacks));
    assert!(in_queue(folder, &changes));
    assert!(!in_queue(folder, &carried));
    assert!(in_queue(folder, &other_type));
    assert!(
        in_queue(folder, &later),
        "the newest stays for a person to see"
    );
}

#[test]
fn a_later_create_that_may_never_be_sent_does_not_take_an_older_refused_one_with_it() {
    let fixture = fixture();
    let folder = &fixture.folder;
    let older = seeded(&fixture, "older", ONE_TO_ONE, json!({}));
    for (id, sent, verdict) in [
        ("taken", "1", "accepted"),
        ("set-aside", "1", "dead"),
        ("held-back", "0", "refused"),
    ] {
        seeded_at(&fixture, id, sent, verdict, ONE_TO_ONE, json!({}));
        folder.clear_answered().unwrap();
        assert!(in_queue(folder, &older), "behind a create {id}");
        execute(folder, "DELETE FROM queue WHERE id = ?1", [id]);
    }

    // The witness: a create still to be sent, or refused by the server, does.
    seeded_at(&fixture, "blocked", "0", "blocked", ONE_TO_ONE, json!({}));
    folder.clear_answered().unwrap();
    assert!(!in_queue(folder, &older));
}

#[test]
fn a_store_holding_such_rows_clears_them_with_no_change_of_format() {
    let shape = |folder: &Folder| {
        let conn = folder.core.conn().unwrap();
        let mut statement = conn
            .prepare("SELECT type, name, sql FROM sqlite_master ORDER BY type, name")
            .unwrap();
        let tables: Vec<(String, String, Option<String>)> = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        (tables, version)
    };
    let fixture = fixture();
    for id in ["31-october", "1-november", "1-november-later"] {
        seeded(&fixture, id, ONE_TO_ONE, json!({}));
    }
    held(&fixture, "from-elsewhere", ONE_TO_ONE, json!({}));
    let before = shape(&fixture.folder);
    let status = fixture.folder.status().unwrap();
    let root = fixture.dir.path().to_path_buf();
    let url = fixture._server.url();
    let Fixture {
        dir,
        folder,
        _server: server,
        ..
    } = fixture;
    drop(folder);

    let folder = Folder::open(
        &root,
        Some(crate::Server {
            url,
            key: "fixture".into(),
        }),
    )
    .unwrap();
    assert_eq!(shape(&folder), before);
    folder.drain().unwrap();

    assert_eq!(ids(&folder), Vec::<String>::new());
    assert_eq!(shape(&folder), before);
    assert_eq!(folder.status().unwrap(), status);
    drop((dir, server));
}

fn refused_naming(folder: &Folder, head: Option<&str>) {
    let conn = folder.core.conn().unwrap();
    for row in store::read_writes(&conn, "WHERE verdict IS NULL", []).unwrap() {
        store::mark_sent(&conn, &row.id).unwrap();
        if row.kind == WriteKind::CreateEdge {
            let mut answer = json!({ "error": { "code": CONSTRAINT, "message": "one-to-one" } });
            if let Some(head) = head {
                answer["error"]["details"] =
                    json!({ "constraint": "cardinality", "log_head": head });
            }
            store::record_refusal(&conn, &row, CONSTRAINT, Some(&answer.to_string()), false)
                .unwrap();
        } else {
            store::record_verdict(
                &conn,
                &row.id,
                &Answered {
                    verdict: Verdict::Accepted,
                    reason: None,
                    answer: None,
                    conflicted_copy_id: None,
                },
            )
            .unwrap();
        }
    }
}

fn edge_event(kind: &str, id: &str, from: &str, to: &str, edge_type: &str, version: i64) -> String {
    json!({
        "event_type": kind,
        "edge": {
            "id": id, "from_id": from, "to_id": to, "edge_type": edge_type,
            "properties": {}, "version": version,
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z",
        },
    })
    .to_string()
}

fn caught_up(fixture: &Fixture, events: &[(&str, &str, String)]) {
    caught_up_trying(fixture, events).unwrap();
}

fn caught_up_trying(fixture: &Fixture, events: &[(&str, &str, String)]) -> Result<()> {
    use crate::scripted::{self, Then};
    let first = events.first().map_or("10", |(id, ..)| id);
    let last = events.last().map_or("10", |(id, ..)| id);
    let mut frames = vec![scripted::copy_marker("stream_cursor", first)];
    frames.extend(
        events
            .iter()
            .map(|(id, kind, payload)| scripted::event(id, kind, payload)),
    );
    frames.push(scripted::copy_marker("stream_live", last));
    let server = &fixture._server;
    for (path, data) in [
        (
            "/types",
            json!(marfa_rules::builtin::shipped_types().unwrap()),
        ),
        (
            "/edge-types",
            json!(marfa_rules::builtin::shipped_edge_types().unwrap()),
        ),
    ] {
        let page = json!({ "data": data, "next_cursor": null }).to_string();
        server.on(path, vec![scripted::certified(scripted::json(200, &page))]);
    }
    server.on("/events", vec![scripted::stream(frames, Then::End)]);
    fixture.folder.core.catch_up().map(|_| ())
}

// The fixture's copy as one hydrated from the scripted server, so a catch-up reads its stream.
fn following(fixture: &Fixture) {
    let conn = fixture.folder.core.conn().unwrap();
    store::meta_set(&conn, store::META_INSTANCE_ID, crate::scripted::INSTANCE).unwrap();
    store::mark_read_only_read(&conn).unwrap();
}

fn stamped(fixture: &Fixture, body: &str, head: Option<&str>) {
    stamped_as(fixture, ONE_TO_ONE, body, head);
}

fn stamped_as(fixture: &Fixture, field: &str, body: &str, head: Option<&str>) {
    following(fixture);
    typed_as(fixture, field, body);
    refused_naming(&fixture.folder, head);
    fixture.folder.drain().unwrap();
    assert_eq!(file_status(&fixture.folder, "a.md").flag, Some("refused"));
}

fn marks(folder: &Folder, path: &str) -> Vec<state::Refused> {
    state::bound_at(&folder.core.conn().unwrap(), path)
        .unwrap()
        .unwrap()
        .writes
        .refused
}

fn cursor(folder: &Folder) -> Option<String> {
    store::meta_get(&folder.core.conn().unwrap(), store::META_EVENT_CURSOR).unwrap()
}

#[test]
fn a_refused_line_clears_when_the_copy_takes_its_edge_from_an_event_after_the_refusal() {
    let fixture = fixture();
    let (dir, folder) = (fixture.dir.path(), &fixture.folder);
    stamped(&fixture, "first", Some("10"));
    let refused = waiting_refused(folder);
    let instance = store::meta_get(&folder.core.conn().unwrap(), store::META_INSTANCE_ID)
        .unwrap()
        .unwrap();
    assert_eq!(
        marks(folder, "a.md")[0].after,
        Some(state::After { instance, head: 10 })
    );
    let text = std::fs::read_to_string(dir.join("a.md")).unwrap();

    caught_up(
        &fixture,
        &[(
            "11",
            "edge.created",
            edge_event(
                "edge.created",
                "elsewhere",
                &fixture.source,
                &fixture.target,
                ONE_TO_ONE,
                1,
            ),
        )],
    );

    assert_eq!(marks(folder, "a.md"), Vec::new());
    assert_eq!(cursor(folder).as_deref(), Some("11"));
    let file = file_status(folder, "a.md");
    assert_eq!(file.flag, None, "{file:?}");
    folder.drain().unwrap();
    assert!(!in_queue(folder, &refused), "the refused create leaves");
    folder.pull().unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("a.md")).unwrap(), text);
}

fn waiting_refused(folder: &Folder) -> String {
    let refused = store::read_writes(
        &folder.core.conn().unwrap(),
        "WHERE verdict = 'refused' AND kind = 'create_edge'",
        [],
    )
    .unwrap();
    assert_eq!(refused.len(), 1, "{refused:?}");
    refused[0].id.clone()
}

fn typed_as(fixture: &Fixture, field: &str, body: &str) {
    let path = fixture.dir.path().join("a.md");
    let text = std::fs::read_to_string(&path).unwrap();
    let rest = text.strip_prefix("---\n").unwrap();
    let end = rest.find("\n---\n").unwrap();
    let frontmatter: String = rest[..=end]
        .split_inclusive('\n')
        .filter(|line| !line.starts_with(&format!("{field}:")))
        .collect();
    std::fs::write(
        &path,
        format!(
            "---\n{field}: \"[[{}]]\"\n{frontmatter}---\n{body}\n",
            fixture.target
        ),
    )
    .unwrap();
    fixture.folder.scan().unwrap();
}

fn made(fixture: &Fixture, id: &str, edge_type: &str) -> (&'static str, String) {
    (
        "edge.created",
        edge_event(
            "edge.created",
            id,
            &fixture.source,
            &fixture.target,
            edge_type,
            1,
        ),
    )
}

fn at(
    id: &'static str,
    (kind, payload): (&'static str, String),
) -> (&'static str, &'static str, String) {
    (id, kind, payload)
}

fn still_refused(folder: &Folder) {
    assert_eq!(marks(folder, "a.md").len(), 1, "the mark stays");
    assert_eq!(file_status(folder, "a.md").flag, Some("refused"));
}

#[test]
fn a_refused_line_stays_for_an_edge_event_at_the_refusals_log_head() {
    let fixture = fixture();
    // The witness is the test above, where the same event at 11 clears a mark stamped at 10.
    stamped(&fixture, "first", Some("11"));
    caught_up(
        &fixture,
        &[at("11", made(&fixture, "elsewhere", ONE_TO_ONE))],
    );
    assert_eq!(
        cursor(&fixture.folder).as_deref(),
        Some("11"),
        "the event was taken"
    );
    still_refused(&fixture.folder);
}

#[test]
fn a_refused_line_stays_for_an_edge_the_copy_read_and_no_event_made() {
    let fixture = fixture();
    stamped(&fixture, "first", Some("10"));
    held(&fixture, "read", ONE_TO_ONE, json!({}));
    caught_up(&fixture, &[]);
    assert!(
        edges_of(&fixture.folder)
            .iter()
            .any(|edge| edge.0 == "read")
    );
    still_refused(&fixture.folder);
}

#[test]
fn an_old_create_and_delete_replayed_after_the_refusal_leave_the_line_and_its_mark() {
    let fixture = fixture();
    let (dir, folder) = (fixture.dir.path(), &fixture.folder);
    stamped(&fixture, "first", Some("13"));
    let text = std::fs::read_to_string(dir.join("a.md")).unwrap();
    caught_up(
        &fixture,
        &[
            at("11", made(&fixture, "old", ONE_TO_ONE)),
            (
                "12",
                "edge.deleted",
                edge_event(
                    "edge.deleted",
                    "old",
                    &fixture.source,
                    &fixture.target,
                    ONE_TO_ONE,
                    1,
                ),
            ),
        ],
    );
    assert_eq!(cursor(folder).as_deref(), Some("12"));
    still_refused(folder);
    folder.pull().unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("a.md")).unwrap(), text);
}

#[test]
fn a_refused_line_the_server_named_no_log_head_for_stays() {
    let fixture = fixture();
    stamped(&fixture, "first", None);
    assert_eq!(marks(&fixture.folder, "a.md")[0].after, None);
    caught_up(
        &fixture,
        &[at("11", made(&fixture, "elsewhere", ONE_TO_ONE))],
    );
    still_refused(&fixture.folder);
}

#[test]
fn a_refused_line_stamped_on_another_instance_stays() {
    let fixture = fixture();
    let folder = &fixture.folder;
    stamped(&fixture, "first", Some("10"));
    {
        let conn = folder.core.conn().unwrap();
        let mut bound = state::bound_at(&conn, "a.md").unwrap().unwrap();
        bound.writes.refused[0].after.as_mut().unwrap().instance = "another".into();
        state::bind(&conn, &bound).unwrap();
    }
    caught_up(
        &fixture,
        &[at("11", made(&fixture, "elsewhere", ONE_TO_ONE))],
    );
    still_refused(folder);
}

#[test]
fn a_refused_line_stays_for_an_event_whose_edge_is_another_type() {
    let fixture = fixture();
    stamped(&fixture, "first", Some("10"));
    caught_up(&fixture, &[at("11", made(&fixture, "about", "about"))]);
    assert!(
        edges_of(&fixture.folder)
            .iter()
            .any(|edge| edge.0 == "about")
    );
    still_refused(&fixture.folder);
}

#[test]
fn a_typed_references_line_clears_and_stays_in_the_file_when_the_body_does_not_link_its_item() {
    let fixture = fixture();
    let (dir, folder) = (fixture.dir.path(), &fixture.folder);
    stamped_as(&fixture, LINK_EDGE, "plain", Some("10"));
    let text = std::fs::read_to_string(dir.join("a.md")).unwrap();
    caught_up(
        &fixture,
        &[at("11", made(&fixture, "elsewhere", LINK_EDGE))],
    );
    assert_eq!(marks(folder, "a.md"), Vec::new());
    folder.pull().unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("a.md")).unwrap(), text);
}

#[test]
fn a_typed_references_line_whose_file_also_links_its_item_keeps_its_mark_and_bytes() {
    let fixture = fixture();
    let (dir, folder) = (fixture.dir.path(), &fixture.folder);
    // The witness is the test above: the same line in a body with no link clears.
    let body = format!("see [[{}]]", fixture.target);
    stamped_as(&fixture, LINK_EDGE, &body, Some("10"));
    let text = std::fs::read_to_string(dir.join("a.md")).unwrap();
    caught_up(
        &fixture,
        &[at("11", made(&fixture, "elsewhere", LINK_EDGE))],
    );
    still_refused(folder);
    folder.pull().unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("a.md")).unwrap(), text);
}

#[test]
fn a_typed_references_line_keeps_its_mark_when_another_client_links_its_item_in_the_body() {
    let fixture = fixture();
    let (dir, folder) = (fixture.dir.path(), &fixture.folder);
    // The witness is the clearing test above: the same line, with no link in the body, clears.
    stamped_as(&fixture, LINK_EDGE, "plain", Some("10"));
    let text = std::fs::read_to_string(dir.join("a.md")).unwrap();
    let updated = body_from_another_client(&fixture, &format!("plain [[{}]]\n", fixture.target));
    caught_up(
        &fixture,
        &[
            ("11", "item.updated", updated),
            at("12", made(&fixture, "elsewhere", LINK_EDGE)),
        ],
    );
    assert_eq!(cursor(folder).as_deref(), Some("12"));
    let body = folder
        .core
        .get(&fixture.source)
        .unwrap()
        .unwrap()
        .properties["body"]
        .clone();
    assert!(
        body.as_str().unwrap().contains(&fixture.target),
        "the copy holds the other client's body: {body}"
    );
    assert!(
        state::bound_at(&folder.core.conn().unwrap(), "a.md")
            .unwrap()
            .unwrap()
            .links
            .is_empty(),
        "the file's record shows no link"
    );
    still_refused(folder);
    folder.pull().unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("a.md")).unwrap(), text);
}

fn body_from_another_client(fixture: &Fixture, body: &str) -> String {
    let held = fixture.folder.core.get(&fixture.source).unwrap().unwrap();
    assert!(
        held.properties.get("body").is_some(),
        "{:?}",
        held.properties
    );
    let mut properties = held.properties.clone();
    properties.insert("body".into(), json!(body));
    json!({
        "event_type": "item.updated",
        "listed": true,
        "item": {
            "id": fixture.source, "type": held.r#type, "properties": properties,
            "state": "active", "tier": "library", "version": held.version + 1,
            "schema_version": 1, "source": "another-client",
            "occurred_at": held.occurred_at, "created_at": held.created_at,
            "updated_at": "2030-01-01T00:00:00Z", "last_activity_at": "2030-01-01T00:00:00Z",
        },
        "metadata": { "tags": [] },
    })
    .to_string()
}

#[test]
fn a_typed_references_line_clears_when_another_client_takes_the_link_out_of_the_body() {
    let fixture = fixture();
    let (dir, folder) = (fixture.dir.path(), &fixture.folder);
    stamped_as(
        &fixture,
        LINK_EDGE,
        &format!("see [[{}]]", fixture.target),
        Some("10"),
    );
    assert_eq!(
        state::bound_at(&folder.core.conn().unwrap(), "a.md")
            .unwrap()
            .unwrap()
            .links,
        std::slice::from_ref(&fixture.target),
        "the file's record still names the link"
    );
    let updated = body_from_another_client(&fixture, "plain\n");
    caught_up(
        &fixture,
        &[
            ("11", "item.updated", updated),
            at("12", made(&fixture, "elsewhere", LINK_EDGE)),
        ],
    );
    assert_eq!(marks(folder, "a.md"), Vec::new());
    folder.pull().unwrap();
    let text = std::fs::read_to_string(dir.join("a.md")).unwrap();
    assert!(
        text.contains(&format!("references: \"[[{}]]\"", fixture.target))
            && text.ends_with("---\nplain\n"),
        "the pull writes the line the body no longer shows: {text}"
    );
}

const FILE: &str = "01a00000-0000-7000-8000-0000000b0d9e";

// The line's other item is a file the copy holds, with bytes and no file in the folder.
fn file_target(fixture: Fixture) -> Fixture {
    let conn = fixture.folder.core.conn().unwrap();
    let catalog = crate::catalog::load(&conn).unwrap();
    let file = store::testing::wire_item(
        FILE,
        "core.file",
        "active",
        "2026-01-01T00:00:00Z",
        json!({
            "title": "budget.pdf",
            "blob_ref": crate::blob::name_of(b"budget"),
            "mime_type": "application/pdf",
        }),
    );
    store::put_server_item(&conn, &file, None, &catalog).unwrap();
    drop(conn);
    Fixture {
        target: FILE.into(),
        ..fixture
    }
}

#[test]
fn a_typed_references_line_beside_an_embed_of_another_file_clears_and_stays_in_the_file() {
    let fixture = file_target(fixture());
    let (dir, folder) = (fixture.dir.path(), &fixture.folder);
    stamped_as(&fixture, LINK_EDGE, "![[diagram.png]]", Some("10"));
    let text = std::fs::read_to_string(dir.join("a.md")).unwrap();
    caught_up(
        &fixture,
        &[at("11", made(&fixture, "elsewhere", LINK_EDGE))],
    );
    assert_eq!(marks(folder, "a.md"), Vec::new());
    folder.pull().unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("a.md")).unwrap(), text);
}

#[test]
fn a_typed_references_line_keeps_its_mark_when_another_client_embeds_its_file_in_the_body() {
    let fixture = file_target(fixture());
    let (dir, folder) = (fixture.dir.path(), &fixture.folder);
    // The witness is the test above: the same line beside an embed of another file clears.
    stamped_as(&fixture, LINK_EDGE, "plain", Some("10"));
    let text = std::fs::read_to_string(dir.join("a.md")).unwrap();
    let updated = body_from_another_client(&fixture, "plain ![[budget.pdf]]\n");
    caught_up(
        &fixture,
        &[
            ("11", "item.updated", updated),
            at("12", made(&fixture, "elsewhere", LINK_EDGE)),
        ],
    );
    assert_eq!(cursor(folder).as_deref(), Some("12"));
    still_refused(folder);
    folder.pull().unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("a.md")).unwrap(), text);
}

#[test]
fn a_has_attachment_line_whose_file_the_body_embeds_keeps_its_mark_only_while_the_query_leaves_the_file_out()
 {
    for (settings, kept) in [
        (json!({ "query": { "types": ["core.note"] } }), true),
        (json!({ "query": {} }), false),
    ] {
        let fixture = file_target(fixture_in(settings.clone()));
        let (dir, folder) = (fixture.dir.path(), &fixture.folder);
        stamped_as(&fixture, "has-attachment", "plain", Some("10"));
        let text = std::fs::read_to_string(dir.join("a.md")).unwrap();
        let updated = body_from_another_client(&fixture, "plain ![[budget.pdf]]\n");
        let made = edge_event(
            "edge.created",
            "elsewhere",
            FILE,
            &fixture.source,
            ATTACHMENT_EDGE,
            1,
        );
        caught_up(
            &fixture,
            &[
                ("11", "item.updated", updated),
                ("12", "edge.created", made),
            ],
        );
        assert_eq!(cursor(folder).as_deref(), Some("12"), "{settings}");
        let line = format!("has-attachment: \"[[{FILE}]]\"");
        if kept {
            still_refused(folder);
            folder.pull().unwrap();
            assert_eq!(std::fs::read_to_string(dir.join("a.md")).unwrap(), text);
            // The witness: without the mark, the pull leaves the line out.
            unflag(folder, "a.md");
            folder.pull().unwrap();
            let pulled = std::fs::read_to_string(dir.join("a.md")).unwrap();
            assert!(!pulled.contains(&line), "{pulled}");
        } else {
            assert_eq!(marks(folder, "a.md"), Vec::new());
            folder.pull().unwrap();
            let pulled = std::fs::read_to_string(dir.join("a.md")).unwrap();
            assert!(
                pulled.contains(&line) && pulled.ends_with("---\nplain ![[budget.pdf]]\n"),
                "{pulled}"
            );
        }
    }
}

#[test]
fn a_watch_that_only_follows_clears_a_refused_line() {
    use crate::scripted::{self, Then};
    use std::sync::atomic::{AtomicBool, Ordering};
    let fixture = fixture();
    let folder = &fixture.folder;
    stamped(&fixture, "first", Some("10"));
    caught_up(&fixture, &[]);
    let (_, kind, payload) = at("11", made(&fixture, "elsewhere", ONE_TO_ONE));
    fixture._server.on(
        "/events",
        vec![scripted::stream(
            vec![
                scripted::copy_marker("stream_cursor", "10"),
                scripted::event("11", kind, &payload),
                scripted::copy_marker("stream_live", "11"),
            ],
            Then::Hold {
                keepalive: None,
                lasting: None,
            },
        )],
    );
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let following = scope.spawn(|| folder.core().follow_observed(&stop, false, |_| {}, |_| {}));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !marks(folder, "a.md").is_empty() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        stop.store(true, Ordering::SeqCst);
        following.join().unwrap().unwrap();
    });
    assert_eq!(marks(folder, "a.md"), Vec::new());
    assert_eq!(cursor(folder).as_deref(), Some("11"));
}

#[test]
fn a_replay_cut_short_after_the_edge_event_keeps_the_clear_it_committed() {
    use crate::scripted::{self, Then};
    let fixture = fixture();
    let folder = &fixture.folder;
    stamped(&fixture, "first", Some("10"));
    caught_up(&fixture, &[]);
    let (_, kind, payload) = at("11", made(&fixture, "elsewhere", ONE_TO_ONE));
    fixture._server.on(
        "/events",
        vec![scripted::stream(
            vec![
                scripted::copy_marker("stream_cursor", "12"),
                scripted::event("11", kind, &payload),
            ],
            Then::End,
        )],
    );
    assert!(
        folder.core.catch_up().is_err(),
        "the replay ended before its head"
    );
    assert_eq!(cursor(folder).as_deref(), Some("11"));
    assert_eq!(marks(folder, "a.md"), Vec::new());
}

#[cfg(debug_assertions)]
#[test]
fn a_clear_that_fails_leaves_the_event_untaken_and_the_mark_for_the_next_pass() {
    let fixture = fixture();
    let folder = &fixture.folder;
    stamped(&fixture, "first", Some("10"));
    {
        let _failing = crate::fault::fail_on_this_thread("refusals-met");
        let (_, kind, payload) = at("11", made(&fixture, "elsewhere", ONE_TO_ONE));
        caught_up_trying(&fixture, &[("11", kind, payload)]).unwrap_err();
    }
    assert_eq!(cursor(folder).as_deref(), Some("10"));
    assert!(!edges_of(folder).iter().any(|edge| edge.0 == "elsewhere"));
    still_refused(folder);

    caught_up(
        &fixture,
        &[at("11", made(&fixture, "elsewhere", ONE_TO_ONE))],
    );
    assert_eq!(marks(folder, "a.md"), Vec::new());
}

#[test]
fn a_refusal_answered_for_a_write_made_for_another_instance_names_no_head() {
    let fixture = fixture();
    let folder = &fixture.folder;
    // The witness is the clearing test above, where the same refusal is stamped.
    following(&fixture);
    lined(fixture.dir.path(), folder, "a.md", &fixture.target, "first");
    refused_naming(folder, Some("10"));
    execute(
        folder,
        "UPDATE queue SET made_for = 'another' WHERE kind = 'create_edge'",
        [],
    );
    folder.drain().unwrap();
    assert_eq!(file_status(folder, "a.md").flag, Some("refused"));
    assert_eq!(marks(folder, "a.md")[0].after, None);
}
