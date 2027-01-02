use marfa_rules::filter::{self, Today};
use marfa_rules::recurrence::Zone;
use rusqlite::StatementStatus;
use rusqlite::types::Value;

use super::compile::{Ask, Filter, Sql, States, selection};
use super::cursor::{Position, Secret};
use super::listing::{By, page_sql, stats_sql};
use super::order::{Order, Sort};
use super::reach::Reach;
use super::search::{Ranking, corpus_sqls, search_sql, snippets_sql};
use crate::app::catalog::Catalog;

const OPEN: &str = "core.open";
const HELD: &str = "core.held";
const SOURCE: &str = "reach-source";

fn reach() -> Reach {
    Reach::testing(&[OPEN], &[HELD], &[SOURCE])
}

fn filtered(text: &str) -> Ask {
    Ask {
        filter: Some(Filter::read(text.to_string(), &Today::on(0, Zone::UTC)).unwrap()),
        ..Ask::default()
    }
}

fn asks() -> Vec<Ask> {
    let mut asks = vec![
        Ask::default(),
        Ask {
            types: vec![OPEN.to_string(), HELD.to_string()],
            ..Ask::default()
        },
        Ask {
            types: vec!["core.*".to_string()],
            ..Ask::default()
        },
        Ask {
            states: States::Named(vec!["trashed".to_string()]),
            ..Ask::default()
        },
        Ask {
            hidden: true,
            source: Some("other".to_string()),
            tier: Some("feed".to_string()),
            tags: vec!["a".to_string()],
            occurred_after: Some("2026-01-01T00:00:00.000Z".to_string()),
            updated_before: Some("2026-01-01T00:00:00.000Z".to_string()),
            ..Ask::default()
        },
        Ask {
            beneath: Some("01920000-0000-7000-8000-000000000000".to_string()),
            ..Ask::default()
        },
    ];
    asks.extend(
        [
            r#"state eq "active""#,
            r#"properties.a eq "x" OR properties.b gt 1"#,
            r#"properties.a contains "x""#,
            "properties.a not_exists",
            r#"tags contains "x""#,
            "tags exists",
            r#"edge[about] eq "01920000-0000-7000-8000-000000000000""#,
            "edge[about] not_exists",
            r#"backref[about] eq "01920000-0000-7000-8000-000000000000""#,
            "backref[about] exists",
            "backref[about] not_exists",
        ]
        .map(filtered),
    );
    asks
}

fn holds(sql: &Sql, wanted: &str, times: usize) -> bool {
    let bound = |value: &Value| matches!(value, Value::Text(text) if text == wanted);
    sql.values.iter().filter(|value| bound(value)).count() >= times
}

fn assert_reached(sql: &Sql, ask: &Ask) {
    let context = format!("{ask:?} compiled to {}", sql.text);
    assert_eq!(sql.text.matches('?').count(), sql.values.len(), "{context}");
    assert!(sql.text.contains(".type IN ("), "{context}");
    assert!(holds(sql, OPEN, 1), "{context}");
    assert!(holds(sql, HELD, 1), "{context}");
    assert!(holds(sql, SOURCE, 1), "{context}");
    let walks = usize::from(ask.beneath.is_some())
        + ask.filter.as_ref().map_or(0, |filter| {
            filter::parse(filter.text())
                .unwrap()
                .terms()
                .into_iter()
                .filter(|term| matches!(term, filter::Term::Edge { backref: true, .. }))
                .count()
        });
    assert!(holds(sql, SOURCE, 1 + walks), "{context}");
}

#[test]
fn every_compiled_read_carries_the_callers_reach() {
    let catalog = Catalog::empty();
    let reach = reach();
    for ask in asks() {
        assert_reached(&selection(&reach, &ask, &catalog, true).unwrap(), &ask);
        let selected = selection(&reach, &ask, &catalog, false).unwrap();
        assert_reached(&selected, &ask);

        let order = Order::listing(&Sort::default(), &ask);
        assert_reached(&page_sql(&selected, &ask, &order, None, 50), &ask);

        for by in [By::State, By::Type, By::Source] {
            assert_reached(&stats_sql(&reach, &ask, &catalog, by, None).unwrap(), &ask);
        }

        for corpus in corpus_sqls(&reach) {
            assert_reached(&corpus, &Ask::default());
        }

        let order = Order::search(&Sort::default());
        assert_reached(
            &search_sql(
                &reach,
                &ask,
                &catalog,
                "word",
                &Ranking([None, None]),
                &order,
                (21, 0, None),
            )
            .unwrap(),
            &ask,
        );
    }
}

#[test]
fn a_named_type_never_widens_the_reach() {
    let catalog = Catalog::empty();
    let ask = Ask {
        types: vec!["core.other".to_string()],
        ..Ask::default()
    };
    let selected = selection(&reach(), &ask, &catalog, false).unwrap();
    assert!(
        selected.text.starts_with("(i.type IN ())"),
        "{}",
        selected.text
    );
    assert!(!holds(&selected, "core.other", 1));
}

#[test]
fn a_cursor_opens_only_under_the_scope_it_was_issued_for() {
    let secret = Secret(vec![7; 32]);
    let position = Position {
        keys: vec![Value::Real(1.5), Value::Text("x".to_string()), Value::Null],
        id: "id".to_string(),
    };
    let cursor = secret.issue("scope", &position.payload()).unwrap();
    let opened = secret.open("scope", &cursor).unwrap();
    let back = Position::from_payload(&opened, 3).unwrap();
    assert_eq!(back.keys, position.keys);

    assert!(secret.open("another", &cursor).is_err());
    assert!(Secret(vec![8; 32]).open("scope", &cursor).is_err());
    let mut tampered = cursor.clone();
    let last = tampered.pop().unwrap();
    tampered.push(if last == '0' { '1' } else { '0' });
    assert!(secret.open("scope", &tampered).is_err());
    assert!(secret.open("scope", "").is_err());
    assert!(Position::from_payload(&opened, 2).is_err());
}

#[test]
fn a_cursor_for_a_page_ending_at_an_item_is_short_and_opens_to_the_same_place() {
    let secret = Secret(vec![7; 32]);
    let place = Position {
        keys: vec![Value::Text("2026-11-13T00:58:34.340Z".to_string())],
        id: "01a1d269-d7e5-7436-a092-ad0f735fe5f9".to_string(),
    };
    let cursor = secret.issue("listing", &place.payload()).unwrap();
    assert!(cursor.len() <= 80, "{} characters: {cursor}", cursor.len());
    assert!(
        cursor
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'),
        "{cursor}"
    );
    let back = Position::from_payload(&secret.open("listing", &cursor).unwrap(), 1).unwrap();
    assert_eq!((&back.keys, &back.id), (&place.keys, &place.id));
    // Witness: the hex of the JSON payload is not a cursor.
    let old = hex::encode([&[0u8; 16][..], place.payload().to_string().as_bytes()].concat());
    assert!(secret.open("listing", &old).is_err());
}

#[test]
fn a_page_of_snippets_is_one_scan_of_the_index() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE VIRTUAL TABLE items_fts USING fts5(
             title, body, description, name, extra, tags, tokenize = 'porter unicode61');",
    )
    .unwrap();
    for seq in 1..=40 {
        conn.execute(
            "INSERT INTO items_fts (rowid, title, body) VALUES (?1, ?2, 'a gardening story')",
            rusqlite::params![seq, format!("Garden number {seq}")],
        )
        .unwrap();
    }
    let sql = snippets_sql("\"garden\"*", &[31, 5, 17]).unwrap();
    let plan: String = conn
        .query_row(
            &format!("EXPLAIN QUERY PLAN {}", sql.text),
            rusqlite::params_from_iter(&sql.values),
            |row| row.get(3),
        )
        .unwrap();
    assert!(
        !plan.contains('='),
        "a scan per entry is asked for, not one scan: {plan}"
    );
    let mut statement = conn.prepare(&sql.text).unwrap();
    let mut found: Vec<i64> = statement
        .query_map(rusqlite::params_from_iter(&sql.values), |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    found.sort_unstable();
    assert_eq!(found, [5, 17, 31]);
    assert!(snippets_sql("\"garden\"*", &[]).is_none());
}

fn put_item(conn: &rusqlite::Connection, id: &str, type_id: &str) {
    conn.execute(
        "INSERT INTO items (id, type, state, tier, source, version, schema_version, \
         occurred_at, created_at, updated_at, last_activity_at, properties) \
         VALUES (?1, ?2, 'active', 'library', 'test', 1, 1, '2026-01-01T00:00:00Z', \
         '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', jsonb('{}'))",
        [id, type_id],
    )
    .unwrap();
}

fn put_parent(conn: &rusqlite::Connection, parent: &str, child: &str) {
    conn.execute(
        "INSERT INTO edges (id, from_id, to_id, edge_type, properties, version, created_at, \
         updated_at) VALUES (?1 || '>' || ?2, ?1, ?2, 'parent-of', jsonb('{}'), 1, \
         '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
        [parent, child],
    )
    .unwrap();
}

#[test]
fn a_walk_beneath_an_item_costs_what_is_beneath_it() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    crate::db::migrate::make_all(&conn).unwrap();
    for id in ["root", "left", "right", "shared", "closed", "behind"] {
        put_item(&conn, id, if id == "closed" { "core.secret" } else { OPEN });
    }
    for (parent, child) in [
        ("root", "left"),
        ("root", "right"),
        ("left", "shared"),
        ("right", "shared"),
        ("shared", "root"),
        ("root", "closed"),
        ("closed", "behind"),
    ] {
        put_parent(&conn, parent, child);
    }
    let catalog = Catalog::empty();
    let ask = Ask {
        beneath: Some("root".to_string()),
        ..Ask::default()
    };
    let order = Order::listing(&Sort::default(), &ask);
    let listed = |types: &[&str]| {
        let reach = Reach::testing(types, &[], &[]);
        let selected = selection(&reach, &ask, &catalog, order.walked()).unwrap();
        let sql = page_sql(&selected, &ask, &order, None, 500);
        let mut statement = conn.prepare(&sql.text).unwrap();
        let ids: Vec<String> = statement
            .query_map(rusqlite::params_from_iter(&sql.values), |row| row.get(2))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        (ids, statement.get_status(StatementStatus::VmStep))
    };
    let (found, alone) = listed(&[OPEN]);
    assert_eq!(found, ["shared", "root", "right", "left"]);
    // Witness: a caller who reads the type between reaches what is behind it.
    assert!(
        listed(&[OPEN, "core.secret"])
            .0
            .contains(&"behind".to_string())
    );

    for at in 0..2_000 {
        let (parent, child) = (format!("other-{at}"), format!("other-child-{at}"));
        put_item(&conn, &parent, "core.elsewhere");
        put_item(&conn, &child, "core.elsewhere");
        put_parent(&conn, &parent, &child);
    }
    let (found, among_many) = listed(&[OPEN]);
    assert_eq!(found, ["shared", "root", "right", "left"]);
    assert!(
        among_many < alone * 2,
        "{among_many} steps among 2,000 connections elsewhere, {alone} without them"
    );
}
