use marfa_rules::schema::{OWN_COLUMNS, OWN_TABLE, OWN_TABLE_TYPE};
use serde_json::{Value, json};

use super::server::{Fault, Item, Row, Server};
use super::*;
use crate::import::{LISTED, LISTED_BYTES};
use crate::run::MAX_ROW_BATCH_BYTES;
use crate::sheet::{NOTE, SHOWN};
use crate::{Method, Report, Step};

fn id(n: u64) -> String {
    format!("01900000-0000-7000-8000-{n:012x}")
}

fn seed(server: &mut Server, rows: &[(u64, Value)]) {
    server.rows.insert(
        rows_key(),
        rows.iter()
            .map(|(n, values)| Row {
                id: id(*n),
                values: values.as_object().unwrap().clone(),
            })
            .collect(),
    );
}

fn price_of(server: &Server, name: &str) -> Value {
    server.rows[&rows_key()]
        .iter()
        .find(|row| row.values["name"] == json!(name))
        .map(|row| row.values["price"].clone())
        .unwrap()
}

fn ops(request: &crate::Request) -> &Vec<Value> {
    request.body.as_ref().unwrap()["operations"]
        .as_array()
        .unwrap()
}

fn accounted(report: &Report, records: usize) {
    assert_eq!(
        total(report),
        records,
        "every record is in exactly one place: {report:?}"
    );
}

fn new_table_import(text: &str) -> Import {
    plan(
        text,
        Target::NewTable {
            title: "Cellar".into(),
        },
        Options {
            name: "cellar".into(),
            ..Options::default()
        },
    )
    .unwrap()
}

#[test]
fn a_new_table_is_made_first_and_then_filled() {
    let mut server = Server::new();
    let report = run(
        new_table_import("Wine Name,Vintage,Price\nRioja,2019,12.5\nFino,2020,8\n"),
        &mut server,
        0,
    );
    assert!(report.complete(), "{report:?}");
    assert_eq!(report.created, 2);
    let table = report.table.clone().unwrap();
    let posts = server.posts();
    assert_eq!(posts.len(), 2);
    assert_eq!(posts[0].path, "/items");
    assert!(posts[0].idempotency_key.is_some());
    let made = posts[0].body.as_ref().unwrap();
    assert_eq!(made["type"], json!(OWN_TABLE_TYPE));
    assert_eq!(made["properties"]["title"], json!("Cellar"));
    assert_eq!(
        made["properties"][OWN_COLUMNS]["vintage"]["type"],
        json!("integer")
    );
    assert_eq!(
        posts[1].path,
        format!("/items/{table}/tables/{OWN_TABLE}/rows")
    );
    assert!(posts[1].idempotency_key.is_some());
    assert!(ops(posts[1]).iter().all(|op| op["op"] == json!("put")));
    assert_eq!(server.rows[&format!("{table}/{OWN_TABLE}")].len(), 2);
}

#[test]
fn a_lost_answer_for_the_new_table_is_settled_by_asking_for_it() {
    let mut server = Server::new();
    server.faults.insert(1, Fault::LoseAfter);
    let report = run(new_table_import("Name\nRioja\n"), &mut server, 0);
    assert!(report.complete(), "{report:?}");
    assert_eq!(server.requests[1].method, Method::Get);
    assert!(server.requests[1].path.starts_with("/items/"));
    assert_eq!(server.items.len(), 1);
    assert_eq!(server.posts().len(), 2);
}

#[test]
fn running_the_same_file_twice_plans_nothing_the_second_time() {
    let text = "Name,Vintage,Price\nRioja,2019,12.5\nFino,2020,8\nCava,2021,6\n";
    let mut server = Server::new();
    let first = run(plan(text, cellar(), keyed("name")).unwrap(), &mut server, 0);
    assert_eq!((first.created, first.complete()), (3, true));
    let sent = server.posts().len();

    let second = run(
        plan(text, cellar(), keyed("name")).unwrap(),
        &mut server,
        100,
    );
    assert_eq!(
        (second.unchanged, second.created, second.updated),
        (3, 0, 0)
    );
    assert_eq!(server.posts().len(), sent, "nothing is written");

    let edited = text.replace("Fino,2020,8", "Fino,2020,9");
    let third = run(
        plan(&edited, cellar(), keyed("name")).unwrap(),
        &mut server,
        200,
    );
    assert_eq!((third.updated, third.unchanged), (1, 2));
    let patch = &ops(server.posts().last().unwrap())[0];
    assert_eq!(patch["op"], json!("patch"));
    assert_eq!(patch["values"], json!({ "price": 9 }));
    assert_eq!(patch["expect"], json!({ "price": 8 }));
    assert_eq!(price_of(&server, "Fino"), json!(9));
}

#[test]
fn a_row_changed_after_the_read_is_left_alone_and_the_rest_is_written() {
    let mut server = Server::new();
    seed(
        &mut server,
        &[
            (1, json!({ "name": "Rioja", "price": 1 })),
            (2, json!({ "name": "Fino", "price": 2 })),
            (3, json!({ "name": "Cava", "price": 3 })),
            (4, json!({ "name": "Port", "price": 4 })),
        ],
    );
    // Two pages are read, so the write is the third request.
    server.faults.insert(
        3,
        Fault::Meddle(|server| {
            server.rows.get_mut(&rows_key()).unwrap()[1]
                .values
                .insert("price".into(), json!(20));
        }),
    );
    let text = "Name,Price\nRioja,10\nFino,200\nCava,30\nPort,4\n";
    let report = run(plan(text, cellar(), keyed("name")).unwrap(), &mut server, 0);
    accounted(&report, 4);
    assert_eq!((report.updated, report.unchanged), (2, 1));
    assert_eq!(report.changed_since_preview.len(), 1);
    assert_eq!(report.changed_since_preview[0].key.as_deref(), Some("Fino"));
    assert_eq!(
        price_of(&server, "Fino"),
        json!(20),
        "the other change is kept"
    );
    assert_eq!(
        (price_of(&server, "Rioja"), price_of(&server, "Cava")),
        (json!(10), json!(30))
    );
    let posts = server.posts();
    assert_eq!(posts.len(), 2);
    assert_ne!(posts[0].idempotency_key, posts[1].idempotency_key);
}

#[test]
fn a_lost_answer_is_settled_by_sending_the_same_write_again_under_its_key() {
    let text = "Name,Price\nRioja,1\nFino,2\nCava,3\n";
    // Written, then not written: either way the same write goes again, and Marfa answers it.
    for fault in [Fault::LoseAfter, Fault::LoseBefore] {
        let mut server = Server::new();
        server.faults.insert(2, fault);
        let report = run(plan(text, cellar(), keyed("name")).unwrap(), &mut server, 0);
        assert!(report.complete(), "{report:?}");
        assert_eq!(report.created, 3);
        assert_eq!(report.undo.row_batches, ["batch-1"], "{report:?}");
        let posts = server.posts();
        assert_eq!(posts.len(), 2);
        assert_eq!(posts[0].idempotency_key, posts[1].idempotency_key);
        assert!(posts[1].idempotency_key.is_some());
        assert_eq!(posts[0].body, posts[1].body);
        assert_eq!(server.rows[&rows_key()].len(), 3);
    }
}

#[test]
fn a_refusal_stops_the_import_and_the_report_stays_true() {
    let text: String = std::iter::once("Name\n".to_string())
        .chain((0..1001).map(|n| format!("Wine {n}\n")))
        .collect();
    let mut server = Server::new();
    server.faults.insert(2, Fault::Status(403, "forbidden"));
    let report = run(
        plan(&text, cellar(), Options::default()).unwrap(),
        &mut server,
        0,
    );
    accounted(&report, 1001);
    assert!(!report.complete());
    assert!(report.stopped.is_some());
    assert_eq!(
        (report.failed.len(), report.not_attempted, report.created),
        (1000, 1, 0)
    );
}

#[test]
fn batches_hold_to_the_count_and_to_the_bytes() {
    let text: String = std::iter::once("Name\n".to_string())
        .chain((0..2500).map(|n| format!("Wine {n}\n")))
        .collect();
    let mut server = Server::new();
    let report = run(
        plan(&text, cellar(), Options::default()).unwrap(),
        &mut server,
        0,
    );
    assert_eq!(report.created, 2500);
    let counts: Vec<usize> = server.posts().iter().map(|post| ops(post).len()).collect();
    assert_eq!(counts, [1000, 1000, 500]);

    let big = "x".repeat(60_000);
    let text: String = std::iter::once("Name,Note\n".to_string())
        .chain((0..40).map(|n| format!("Wine {n},{big}\n")))
        .collect();
    let mut server = Server::new();
    let report = run(
        plan(&text, cellar(), Options::default()).unwrap(),
        &mut server,
        0,
    );
    assert_eq!(report.created, 40);
    let posts = server.posts();
    assert!(posts.len() >= 3);
    for post in &posts {
        let bytes = serde_json::to_vec(post.body.as_ref().unwrap())
            .unwrap()
            .len();
        assert!(bytes <= MAX_ROW_BATCH_BYTES, "{bytes}");
    }
    assert_eq!(posts.iter().map(|post| ops(post).len()).sum::<usize>(), 40);
}

fn books() -> Target {
    let Value::Object(fields) = json!({
        "isbn": { "type": "string", "label": "ISBN" },
        "title": { "type": "string", "label": "Title", "required": true },
        "pages": { "type": "integer", "label": "Pages" },
    }) else {
        unreachable!()
    };
    Target::Items {
        type_id: "book".into(),
        fields,
    }
}

fn shelf() -> Options {
    Options {
        name: "shelf".into(),
        key: Some("isbn".into()),
        ..Options::default()
    }
}

fn book<'a>(server: &'a Server, isbn: &str) -> &'a Item {
    server
        .items
        .values()
        .find(|item| item.source_id.as_deref() == Some(isbn))
        .unwrap()
}

#[test]
fn items_are_matched_on_a_field_and_changed_by_version() {
    let text = "ISBN,Title,Pages,Tags\n111,Dune,412,\"sf, classic\"\n222,Emma,474,\n";
    let mut server = Server::new();
    let first = run(plan(text, books(), shelf()).unwrap(), &mut server, 0);
    assert_eq!((first.created, first.complete()), (2, true));
    let dune = book(&server, "111");
    assert_eq!(dune.source.as_deref(), Some("import:book/shelf"));
    assert_eq!(dune.tags, ["sf", "classic"]);
    let body = server.posts()[0].body.clone().unwrap();
    assert_eq!(
        (body["mode"].clone(), body["atomic"].clone()),
        (json!("upsert"), json!(false))
    );

    let second = run(plan(text, books(), shelf()).unwrap(), &mut server, 100);
    assert_eq!(
        (second.unchanged, second.created, second.updated),
        (2, 0, 0)
    );
    assert_eq!(server.posts().len(), 1);

    let edited = text.replace("Emma", "Persuasion");
    let third = run(plan(&edited, books(), shelf()).unwrap(), &mut server, 200);
    assert_eq!((third.updated, third.unchanged), (1, 1));
    let entry = &server.posts().last().unwrap().body.as_ref().unwrap()["items"][0];
    assert_eq!(entry["version"], json!(1));
    assert_eq!(entry["source_id"], json!("222"));
    assert_eq!(entry["properties"], json!({ "title": "Persuasion" }));
    assert_eq!(book(&server, "222").version, 2);
}

#[test]
fn an_item_changed_since_it_was_read_is_left_alone() {
    let text = "ISBN,Title\n111,Dune\n222,Emma\n";
    let mut server = Server::new();
    run(plan(text, books(), shelf()).unwrap(), &mut server, 0);
    server.faults.insert(
        server.requests.len() + 2,
        Fault::Meddle(|server| {
            for item in server
                .items
                .values_mut()
                .filter(|item| item.source_id.as_deref() == Some("222"))
            {
                item.edit("title", json!("Emma, 1815"));
            }
        }),
    );
    let report = run(
        plan(
            &text
                .replace("Dune", "Dune Messiah")
                .replace("Emma", "Mansfield Park"),
            books(),
            shelf(),
        )
        .unwrap(),
        &mut server,
        100,
    );
    accounted(&report, 2);
    assert_eq!((report.updated, report.changed_since_preview.len()), (1, 1));
    assert_eq!(
        book(&server, "222").properties["title"],
        json!("Emma, 1815")
    );
}

#[test]
fn a_blank_cell_clears_only_when_asked() {
    let mut server = Server::new();
    run(
        plan("ISBN,Title,Pages\n111,Dune,412\n", books(), shelf()).unwrap(),
        &mut server,
        0,
    );
    let text = "ISBN,Title,Pages\n111,Dune,\n";
    let kept = run(plan(text, books(), shelf()).unwrap(), &mut server, 100);
    assert_eq!(kept.unchanged, 1);
    let options = Options {
        clear: true,
        ..shelf()
    };
    let cleared = run(plan(text, books(), options).unwrap(), &mut server, 200);
    assert_eq!(cleared.updated, 1);
    let sent = &server.posts().last().unwrap().body.as_ref().unwrap()["items"][0];
    assert_eq!(sent["properties_mode"], json!("replace"));
    assert!(book(&server, "111").properties.get("pages").is_none());
}

fn shelved(server: &mut Server, isbn: &str, title: &str, tags: &[&str], state: &str) -> String {
    let id = id(900 + server.items.len() as u64);
    let mut item = Item::new(
        &id,
        "book",
        Some("import:book/shelf"),
        Some(isbn),
        json!({ "title": title }).as_object().unwrap().clone(),
        tags.iter().map(ToString::to_string).collect(),
        1,
    );
    item.state = state.into();
    server.items.insert(id.clone(), item);
    id
}

fn entry(server: &Server, at: usize) -> Value {
    server.posts().last().unwrap().body.as_ref().unwrap()["items"][at].clone()
}

#[test]
fn tags_are_sent_only_when_the_file_maps_tags() {
    let mut server = Server::new();
    shelved(&mut server, "111", "Dune", &["sf"], "active");
    server.faults.insert(
        2,
        Fault::Meddle(|server| {
            for item in server.items.values_mut() {
                item.tags = vec!["sf".into(), "read".into()];
            }
        }),
    );
    let report = run(
        plan("ISBN,Title\n111,Dune Messiah\n", books(), shelf()).unwrap(),
        &mut server,
        0,
    );
    assert_eq!(report.updated, 1, "{report:?}");
    assert!(entry(&server, 0).get("tags").is_none());
    assert_eq!(book(&server, "111").tags, ["sf", "read"], "kept");

    let report = run(
        plan(
            "ISBN,Title,Tags\n111,Dune Messiah,\"sf, classic\"\n",
            books(),
            shelf(),
        )
        .unwrap(),
        &mut server,
        100,
    );
    assert_eq!(report.updated, 1, "{report:?}");
    assert_eq!(entry(&server, 0)["tags"], json!(["sf", "classic"]));
    assert_eq!(entry(&server, 0)["read_tags"], json!(["sf", "read"]));
    assert_eq!(book(&server, "111").tags, ["sf", "classic"]);
}

#[test]
fn rows_with_no_key_go_only_into_an_empty_table() {
    let text = "Name,Price\nRioja,1\nFino,2\n";
    let mut server = Server::new();
    seed(&mut server, &[(1, json!({ "name": "Rioja", "price": 1 }))]);
    let report = run(
        plan(text, cellar(), Options::default()).unwrap(),
        &mut server,
        0,
    );
    accounted(&report, 2);
    assert!(
        report
            .stopped
            .as_deref()
            .is_some_and(|why| why.contains("already holds rows")),
        "{report:?}"
    );
    assert_eq!((report.created, report.not_attempted), (0, 2));
    assert!(server.posts().is_empty());
    assert_eq!(server.rows[&rows_key()].len(), 1);

    let mut empty = Server::new();
    let report = run(
        plan(text, cellar(), Options::default()).unwrap(),
        &mut empty,
        0,
    );
    assert_eq!((report.created, report.complete()), (2, true));
}

#[test]
fn items_with_no_key_are_refused_before_anything_is_read() {
    let options = Options {
        name: "shelf".into(),
        ..Options::default()
    };
    let refused = plan("Title\nDune\n", books(), options).unwrap_err();
    assert!(
        matches!(&refused, Refusal::Choice(why) if why.contains("needs a key")),
        "{refused}"
    );
}

#[test]
fn an_id_that_matches_nothing_is_refused_and_one_that_matches_is_patched() {
    let mut server = Server::new();
    seed(&mut server, &[(1, json!({ "name": "Rioja", "price": 1 }))]);
    let text = format!("ID,Price\n{},5\n{},6\n", id(1), id(77));
    let report = run(
        plan(&text, cellar(), Options::default()).unwrap(),
        &mut server,
        0,
    );
    accounted(&report, 2);
    assert_eq!((report.updated, report.refused.len()), (1, 1));
    assert!(
        report.refused[0].reasons[0]
            .message
            .contains("matches no row")
    );
    let posts = server.posts();
    assert_eq!(posts.len(), 1);
    assert_eq!(ops(posts[0]).len(), 1);
    assert_eq!(ops(posts[0])[0]["op"], json!("patch"));
    assert!(ops(posts[0])[0].get("expect").is_some());
    assert_eq!(
        server.rows[&rows_key()].len(),
        1,
        "no row is made under the file's id"
    );

    let mut items = Server::new();
    let held = shelved(&mut items, "111", "Dune", &[], "active");
    let text = format!("ID,Title\n{held},Dune Messiah\n{},Emma\n", id(78));
    let report = run(
        plan(
            &text,
            books(),
            Options {
                name: "shelf".into(),
                ..Options::default()
            },
        )
        .unwrap(),
        &mut items,
        0,
    );
    assert_eq!((report.updated, report.refused.len()), (1, 1), "{report:?}");
    assert_eq!(items.items.len(), 1, "no item is made under the file's id");
}

#[test]
fn an_archived_item_is_changed_and_one_in_the_bin_is_refused() {
    let mut server = Server::new();
    shelved(&mut server, "111", "Dune", &[], "archived");
    shelved(&mut server, "222", "Emma", &[], "trashed");
    let text = "ISBN,Title\n111,Dune Messiah\n222,Persuasion\n333,Kim\n";
    let report = run(plan(text, books(), shelf()).unwrap(), &mut server, 0);
    accounted(&report, 3);
    assert_eq!(
        (report.updated, report.created, report.refused.len()),
        (1, 1, 1),
        "{report:?}"
    );
    assert!(report.refused[0].reasons[0].message.contains("in the bin"));
    assert_eq!(server.items.len(), 3, "no copy of an item is made");
    assert_eq!(
        book(&server, "111").properties["title"],
        json!("Dune Messiah")
    );
    assert_eq!(book(&server, "111").state, "archived");
    let list = &server.requests[0];
    assert!(list.query.contains(&("state".into(), "any".into())));
    assert_eq!(entry(&server, 0)["version"], json!(1));
}

#[test]
fn an_entry_with_an_unknown_outcome_is_asked_again_with_its_page_under_its_key() {
    let text = "ISBN,Title\n111,Dune\n222,Emma\n";
    for fault in [Fault::UnknownWritten, Fault::UnknownNotWritten] {
        let mut server = Server::new();
        server.faults.insert(2, fault);
        let report = run(plan(text, books(), shelf()).unwrap(), &mut server, 0);
        assert_eq!((report.created, report.complete()), (2, true), "{report:?}");
        assert_eq!(report.undo.created_items.len(), 2, "{report:?}");
        let posts = server.posts();
        assert_eq!(posts.len(), 2);
        assert_eq!(posts[0].idempotency_key, posts[1].idempotency_key);
        assert_eq!(posts[0].body, posts[1].body);
        assert_eq!(server.items.len(), 2);
        assert!(report.failed.is_empty());
    }
}

fn dune_with_pages(server: &mut Server) {
    shelved(server, "111", "Dune", &[], "active");
    for item in server.items.values_mut() {
        item.edit("pages", json!(412));
    }
}

#[test]
fn a_lost_answer_to_a_saved_write_is_reported_saved_though_another_writer_changed_the_item() {
    let mut server = Server::new();
    dune_with_pages(&mut server);
    server.faults.insert(2, Fault::LoseAfter);
    server.faults.insert(
        3,
        Fault::Meddle(|server| {
            for item in server.items.values_mut() {
                item.edit("pages", json!(500));
            }
        }),
    );
    let report = run(
        plan("ISBN,Title,Pages\n111,Dune Messiah,412\n", books(), shelf()).unwrap(),
        &mut server,
        0,
    );
    assert_eq!(
        (report.updated, report.changed_since_preview.len()),
        (1, 0),
        "{report:?}"
    );
    assert_eq!(report.undo.changed_items.len(), 1, "{report:?}");
    let dune = book(&server, "111");
    assert_eq!(dune.properties["title"], json!("Dune Messiah"));
    assert_eq!(dune.properties["pages"], json!(500));
    assert!(report.complete(), "{report:?}");
}

#[test]
fn a_lost_write_that_was_not_saved_is_not_reported_saved_though_another_writer_set_its_values() {
    let mut server = Server::new();
    dune_with_pages(&mut server);
    server.faults.insert(2, Fault::LoseBefore);
    server.faults.insert(
        3,
        Fault::Meddle(|server| {
            for item in server.items.values_mut() {
                item.edit("title", json!("Dune Messiah"));
            }
        }),
    );
    let report = run(
        plan("ISBN,Title,Pages\n111,Dune Messiah,412\n", books(), shelf()).unwrap(),
        &mut server,
        0,
    );
    assert_eq!(
        (report.updated, report.changed_since_preview.len()),
        (0, 1),
        "{report:?}"
    );
    assert!(report.undo.changed_items.is_empty(), "{report:?}");
    assert_eq!(book(&server, "111").version, 3, "only the other writer's");
}

#[test]
fn a_lost_row_write_that_was_not_saved_is_not_reported_saved_though_another_writer_set_its_values()
{
    let mut server = Server::new();
    seed(&mut server, &[(1, json!({ "name": "Rioja", "price": 2 }))]);
    server.faults.insert(2, Fault::LoseBefore);
    server.faults.insert(
        3,
        Fault::Meddle(|server| {
            server.rows.get_mut(&rows_key()).unwrap()[0]
                .values
                .insert("price".into(), json!(5));
        }),
    );
    let report = run(
        plan("Name,Price\nRioja,5\n", cellar(), keyed("name")).unwrap(),
        &mut server,
        0,
    );
    assert_eq!(
        (report.updated, report.changed_since_preview.len()),
        (0, 1),
        "{report:?}"
    );
    assert!(report.undo.row_batches.is_empty(), "{report:?}");
}

#[test]
fn a_write_whose_every_answer_is_lost_is_left_unsettled() {
    let mut server = Server::new();
    for request in 2..=6 {
        server.faults.insert(request, Fault::LoseAfter);
    }
    let report = run(
        plan("ISBN,Title\n111,Dune\n", books(), shelf()).unwrap(),
        &mut server,
        0,
    );
    assert_eq!(
        (report.created, report.unsettled.len()),
        (0, 1),
        "{report:?}"
    );
    assert_eq!(server.posts().len(), 5);
    assert!(report.stopped.is_some(), "{report:?}");
    accounted(&report, 1);
}

#[test]
fn the_report_marks_the_request_in_flight_unsettled() {
    let text: String = std::iter::once("Name\n".to_string())
        .chain((0..1500).map(|n| format!("Wine {n}\n")))
        .collect();
    let mut machine = Machine::with_ids(
        plan(&text, cellar(), Options::default()).unwrap(),
        true,
        Box::new(Counter(0)),
    );
    let mut server = Server::new();
    let mut step = machine.start();
    loop {
        let crate::Step::Send(request) = step else {
            panic!("the import ended before a write");
        };
        if request.method == Method::Post {
            break;
        }
        step = machine.feed(server.handle(&request));
    }
    let report = machine.report();
    assert_eq!(report.unsettled.len(), 1000, "{report:?}");
    assert_eq!(report.not_attempted, 500);
    accounted(&report, 1500);
}

#[test]
fn the_report_keeps_what_undoing_the_import_needs() {
    let mut server = Server::new();
    let text = "Name,Price\nRioja,1\nFino,2\n";
    let report = run(
        plan(text, cellar(), Options::default()).unwrap(),
        &mut server,
        0,
    );
    assert_eq!(report.undo.row_batches, ["batch-1"]);

    let mut items = Server::new();
    shelved(&mut items, "111", "Dune", &[], "active");
    let text = "ISBN,Title\n111,Dune Messiah\n222,Emma\n";
    let report = run(plan(text, books(), shelf()).unwrap(), &mut items, 0);
    assert_eq!((report.created, report.updated), (1, 1), "{report:?}");
    assert_eq!(
        report.undo.created_items,
        [book(&items, "222").id.as_str().into()]
    );
    let changed = &report.undo.changed_items;
    assert_eq!(changed.len(), 1);
    assert_eq!(*changed[0].id, book(&items, "111").id);
    assert_eq!((changed[0].before, changed[0].after), (Some(1), Some(2)));
}

#[test]
fn many_changed_rows_cost_one_read_and_one_resend_not_one_resend_each() {
    let mut server = Server::new();
    let rows: Vec<(u64, Value)> = (1..=300)
        .map(|n| (n, json!({ "name": format!("Wine {n}"), "price": 1 })))
        .collect();
    seed(&mut server, &rows);
    let text: String = std::iter::once("Name,Price\n".to_string())
        .chain((1..=300).map(|n| format!("Wine {n},2\n")))
        .collect();
    // 100 pages are read, so the write is the 101st request.
    server.faults.insert(
        101,
        Fault::Meddle(|server| {
            for row in server
                .rows
                .get_mut(&rows_key())
                .unwrap()
                .iter_mut()
                .take(50)
            {
                row.values.insert("price".into(), json!(9));
            }
        }),
    );
    let report = run(
        plan(&text, cellar(), keyed("name")).unwrap(),
        &mut server,
        0,
    );
    accounted(&report, 300);
    assert_eq!(
        (report.updated, report.changed_since_preview.len()),
        (250, 50),
        "{report:?}"
    );
    assert_eq!(server.posts().len(), 2, "the batch is sent again once");
    assert!(
        server.requests.len() <= 101 + 1 + 100 + 1,
        "{} requests",
        server.requests.len()
    );
}

#[test]
fn a_new_table_import_with_an_id_column_creates_what_the_preview_called_new() {
    let text = format!("ID,Name\n{},Rioja\n{},Fino\n", id(1), id(2));
    let counts = preview(new_table_import(&text), &mut Server::new()).counts;
    assert_eq!((counts.new, counts.refused), (2, 0));

    let mut server = Server::new();
    let report = run(new_table_import(&text), &mut server, 100);
    assert!(report.complete(), "{report:?}");
    assert_eq!((report.created, report.refused.len()), (2, 0));
    let table = report.table.clone().unwrap();
    let ids: Vec<&str> = server.rows[&format!("{table}/{OWN_TABLE}")]
        .iter()
        .map(|row| row.id.as_str())
        .collect();
    assert_eq!(ids, [id(1), id(2)]);
}

#[test]
fn a_page_always_answered_unknown_stops_with_a_true_report() {
    let mut server = Server::new();
    server.always_unknown = true;
    let report = run(
        plan("ISBN,Title\n111,Dune\n222,Emma\n", books(), shelf()).unwrap(),
        &mut server,
        0,
    );
    accounted(&report, 2);
    assert!(report.stopped.is_some(), "{report:?}");
    assert_eq!(
        (report.created, report.failed.len(), report.unsettled.len()),
        (0, 0, 2),
        "an earlier send may still land, so the records are not called failed"
    );
    assert!(server.items.is_empty(), "nothing was written");
    assert!(server.posts().len() <= 4, "{} posts", server.posts().len());
}

#[test]
fn tags_equal_to_the_ones_read_are_not_sent_so_a_tag_added_meanwhile_stays() {
    let mut server = Server::new();
    shelved(&mut server, "111", "Dune", &["sf"], "active");
    server.faults.insert(
        2,
        Fault::Meddle(|server| {
            for item in server.items.values_mut() {
                item.tags = vec!["sf".into(), "read".into()];
            }
        }),
    );
    let report = run(
        plan("ISBN,Title,Tags\n111,Dune Messiah,sf\n", books(), shelf()).unwrap(),
        &mut server,
        0,
    );
    assert_eq!(report.updated, 1, "{report:?}");
    assert!(entry(&server, 0).get("tags").is_none());
    assert_eq!(book(&server, "111").tags, ["sf", "read"]);
}

#[test]
fn a_tag_only_change_moves_the_version_the_report_names() {
    let mut server = Server::new();
    shelved(&mut server, "111", "Dune", &["sf"], "active");
    let report = run(
        plan(
            "ISBN,Title,Tags\n111,Dune,\"sf, classic\"\n",
            books(),
            shelf(),
        )
        .unwrap(),
        &mut server,
        0,
    );
    assert_eq!(report.updated, 1, "{report:?}");
    let changed = &report.undo.changed_items;
    assert_eq!((changed[0].before, changed[0].after), (Some(1), Some(2)));
}

#[test]
fn an_import_that_stops_still_reads_the_versions_of_the_items_it_changed() {
    let mut server = Server::new();
    server.page = 5000;
    for n in 0..5001_u64 {
        let item = Item::new(
            &id(10_000 + n),
            "book",
            Some("import:book/shelf"),
            Some(&n.to_string()),
            json!({ "title": "Old" }).as_object().unwrap().clone(),
            Vec::new(),
            1,
        );
        server.items.insert(item.id.clone(), item);
    }
    let text: String = std::iter::once("ISBN,Title\n".to_string())
        .chain((0..5001).map(|n| format!("{n},New\n")))
        .collect();
    // Twelve pages are read, then the first page is written and the second refused.
    server.faults.insert(14, Fault::Status(403, "forbidden"));
    let report = run(plan(&text, books(), shelf()).unwrap(), &mut server, 0);
    accounted(&report, 5001);
    assert!(report.stopped.is_some(), "{:?}", report.stopped);
    assert_eq!((report.updated, report.failed.len()), (5000, 1));
    let changed = &report.undo.changed_items;
    assert_eq!(changed.len(), 5000);
    assert!(
        changed
            .iter()
            .all(|item| (item.before, item.after) == (Some(1), Some(2)))
    );
}

#[test]
fn an_entry_skipped_is_not_reported_unknown_with_the_written_ones() {
    let mut server = Server::new();
    shelved(&mut server, "111", "Dune", &[], "active");
    server.faults.insert(1, Fault::UnknownNotWritten);
    let request = crate::Request {
        method: Method::Post,
        path: "/items/bulk".into(),
        query: Vec::new(),
        body: Some(json!({ "mode": "upsert", "atomic": false, "items": [
            { "id": id(1), "type": "book", "source": "import:book/shelf", "source_id": "111", "properties": { "title": "Dune" } },
            { "id": id(2), "type": "book", "source": "import:book/shelf", "source_id": "222", "properties": { "title": "Emma" } },
        ] })),
        idempotency_key: None,
        delay_secs: 0,
        most_values: None,
        among: None,
    };
    let crate::Answer::Reply { body, .. } = server.handle(&request) else {
        panic!("no answer");
    };
    assert_eq!(body["results"][0]["outcome"], json!("skipped"));
    assert_eq!(body["results"][1]["outcome"], json!("errored"));
    assert!(
        server
            .items
            .values()
            .all(|item| item.source_id.as_deref() != Some("222"))
    );
}

fn rows_with_two_wines(server: &mut Server) {
    seed(
        server,
        &[
            (1, json!({ "name": "Rioja", "price": 1 })),
            (2, json!({ "name": "Fino", "price": 2 })),
        ],
    );
}

#[test]
fn a_file_id_that_is_not_the_matched_rows_id_refuses_the_record() {
    let mut server = Server::new();
    rows_with_two_wines(&mut server);
    let text = format!(
        "ID,Name,Price\n{},Rioja,5\n{},Fino,6\n,Port,7\n{},Cava,8\n",
        id(1),
        id(1),
        id(2)
    );
    let report = run(
        plan(&text, cellar(), keyed("name")).unwrap(),
        &mut server,
        100,
    );
    accounted(&report, 4);
    assert_eq!(
        (report.updated, report.created, report.refused.len()),
        (1, 1, 2),
        "{report:?}"
    );
    let positions: Vec<_> = report.refused.iter().map(|one| one.position).collect();
    assert_eq!(
        positions,
        [
            crate::sheet::Position::Line(3),
            crate::sheet::Position::Line(5)
        ]
    );
    assert_eq!(price_of(&server, "Fino"), json!(2), "left alone");
    assert_eq!(server.rows[&rows_key()].len(), 3, "no row for Cava");
}

#[test]
fn a_file_id_that_is_not_the_matched_items_id_refuses_the_record() {
    let mut server = Server::new();
    let dune = shelved(&mut server, "111", "Dune", &[], "active");
    shelved(&mut server, "444", "Kim", &[], "active");
    let other = id(500);
    server.items.insert(
        other.clone(),
        Item::new(
            &other,
            "book",
            None,
            None,
            json!({ "title": "Emma" }).as_object().unwrap().clone(),
            Vec::new(),
            1,
        ),
    );
    let text = format!(
        "ISBN,ID,Title\n111,{dune},Dune Messiah\n222,{other},Persuasion\n333,,Hamlet\n444,{other},Ulysses\n"
    );
    let report = run(plan(&text, books(), shelf()).unwrap(), &mut server, 100);
    accounted(&report, 4);
    assert_eq!(
        (report.updated, report.created, report.refused.len()),
        (1, 1, 2),
        "{report:?}"
    );
    assert_eq!(server.items.len(), 4);
    assert_eq!(server.items[&other].properties["title"], json!("Emma"));
    assert_eq!(book(&server, "444").properties["title"], json!("Kim"));
}

fn previewed(import: Import, from: u64) -> Machine {
    Machine::with_ids(import, false, Box::new(Counter(from)))
}

#[test]
fn a_confirmed_preview_saves_what_it_showed_and_leaves_what_changed_since() {
    let text = "Name,Price\nRioja,12\nFino,9\n";
    let mut server = Server::new();
    seed(
        &mut server,
        &[
            (1, json!({ "name": "Rioja", "price": 10 })),
            (2, json!({ "name": "Fino", "price": 8 })),
        ],
    );
    let mut machine = previewed(plan(text, cellar(), keyed("name")).unwrap(), 0);
    let shown = drive(&mut machine, &mut server);
    assert_eq!(shown.preview.as_ref().unwrap().counts.changed, 2);
    assert_eq!(server.posts().len(), 0, "a preview writes nothing");

    server.rows.get_mut(&rows_key()).unwrap()[1]
        .values
        .insert("price".into(), json!(7));
    let mut step = machine.confirm();
    let report = loop {
        match step {
            crate::Step::Done(report) => break *report,
            crate::Step::Send(request) => step = machine.feed(server.handle(&request)),
        }
    };
    assert_eq!(report.updated, 1, "{report:?}");
    assert_eq!(report.changed_since_preview.len(), 1, "{report:?}");
    assert_eq!(price_of(&server, "Rioja"), json!(12));
    assert_eq!(price_of(&server, "Fino"), json!(7));
    accounted(&report, 2);
}

#[test]
fn confirming_a_preview_of_a_new_table_makes_the_table_and_fills_it() {
    let mut server = Server::new();
    let mut machine = previewed(new_table_import("Name,Price\nRioja,12\nFino,9\n"), 0);
    let shown = drive(&mut machine, &mut server);
    assert!(shown.table.is_none());
    assert!(server.posts().is_empty());
    let mut step = machine.confirm();
    let report = loop {
        match step {
            crate::Step::Done(report) => break *report,
            crate::Step::Send(request) => step = machine.feed(server.handle(&request)),
        }
    };
    assert_eq!((report.created, report.complete()), (2, true), "{report:?}");
    assert!(report.table.is_some());
}

#[test]
fn an_interrupt_between_requests_reports_the_unsent_batch_as_not_attempted() {
    let text: String = std::iter::once("Name\n".to_string())
        .chain((0..1500).map(|n| format!("Wine {n}\n")))
        .collect();
    let mut machine = Machine::with_ids(
        plan(&text, cellar(), Options::default()).unwrap(),
        true,
        Box::new(Counter(0)),
    );
    let mut server = Server::new();
    let mut step = machine.start();
    let mut writes = 0;
    let report = loop {
        let crate::Step::Send(request) = step else {
            panic!("the import ended before the interrupt");
        };
        if request.method == Method::Post {
            if writes == 1 {
                break machine.interrupt("Stopped.".into());
            }
            writes += 1;
        }
        step = machine.feed(server.handle(&request));
    };
    assert_eq!(
        (report.created, report.not_attempted),
        (1000, 500),
        "{report:?}"
    );
    assert!(report.unsettled.is_empty());
    assert_eq!(report.stopped.as_deref(), Some("Stopped."));
    accounted(&report, 1500);
}

#[test]
fn a_write_whose_key_was_in_flight_stays_unsettled_when_the_resend_is_held_unsent() {
    let mut server = Server::new();
    server.faults.insert(2, Fault::InFlight(1));
    let mut machine = Machine::with_ids(
        plan("Name\nRioja\n", cellar(), Options::default()).unwrap(),
        true,
        Box::new(Counter(0)),
    );
    let mut step = machine.start();
    let report = loop {
        let crate::Step::Send(request) = step else {
            panic!("the import ended before the resend");
        };
        if request.method == Method::Post && request.delay_secs > 0 {
            break machine.interrupt("Cut off.".into());
        }
        step = machine.feed(server.handle(&request));
    };
    assert_eq!(
        (report.unsettled.len(), report.not_attempted),
        (1, 0),
        "{report:?}"
    );
}

#[test]
fn an_interrupt_with_the_table_maybe_made_keeps_its_id_in_the_report_and_every_later_one() {
    let mut machine = previewed(new_table_import("Name,Price\nRioja,12\n"), 0);
    let _ = machine.start();
    let crate::Step::Send(make) = machine.confirm() else {
        panic!("the table is made first");
    };
    let table = make.body.as_ref().unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let crate::Step::Send(_) = machine.feed(crate::Answer::Lost) else {
        panic!("a lost answer is checked for");
    };
    let report = machine.interrupt("Cut off.".into());
    assert!(report.table.is_none());
    assert_eq!(report.table_maybe.as_deref(), Some(table.as_str()));
    let stopped = report.stopped.as_deref().unwrap();
    assert!(stopped.contains(&table), "{stopped}");
    assert!(stopped.contains("may or may not exist"), "{stopped}");
    assert_eq!(
        machine.report().table_maybe.as_deref(),
        Some(table.as_str())
    );
}

#[test]
fn an_interrupt_before_the_table_is_sent_names_no_table() {
    let mut machine = previewed(new_table_import("Name,Price\nRioja,12\n"), 0);
    let _ = machine.start();
    let crate::Step::Send(_) = machine.confirm() else {
        panic!("the table is made first");
    };
    let report = machine.interrupt("Cut off.".into());
    assert_eq!(report.stopped.as_deref(), Some("Cut off."));
    assert_eq!(report.table_maybe, None);
}

fn first_entries(server: &Server) -> Vec<Value> {
    server.posts()[0].body.as_ref().unwrap()["items"]
        .as_array()
        .unwrap()
        .clone()
}

#[test]
fn items_are_read_and_written_under_a_source_bound_to_their_type() {
    let mut server = Server::new();
    let report = run(
        plan("ISBN,Title\n111,Dune\n", books(), shelf()).unwrap(),
        &mut server,
        0,
    );
    assert_eq!(report.created, 1, "{report:?}");
    assert!(
        server.requests[0]
            .query
            .contains(&("source".into(), "import:book/shelf".into())),
        "{:?}",
        server.requests[0].query
    );
    assert_eq!(
        first_entries(&server)[0]["source"],
        json!("import:book/shelf")
    );
    assert_eq!(
        book(&server, "111").source.as_deref(),
        Some("import:book/shelf")
    );

    // The same name under another type is another source: nothing of the books is found or touched.
    let Value::Object(fields) = json!({ "title": { "type": "string", "label": "Title" } }) else {
        unreachable!()
    };
    let films = Target::Items {
        type_id: "film".into(),
        fields,
    };
    let report = run(
        plan("ISBN,Title\n111,Dune\n", films, shelf()).unwrap(),
        &mut server,
        100,
    );
    assert_eq!((report.created, report.updated), (1, 0), "{report:?}");
    assert_eq!(server.items.len(), 2);
}

#[test]
fn every_create_names_version_zero_and_no_tags_read() {
    let mut server = Server::new();
    let text = "ISBN,Title,Tags\n111,Dune,sf\n222,Emma,\n";
    run(plan(text, books(), shelf()).unwrap(), &mut server, 0);
    for entry in first_entries(&server) {
        assert_eq!(entry["version"], json!(0), "{entry}");
        assert!(entry.get("read_tags").is_none(), "{entry}");
    }
    assert_eq!(server.items.len(), 2);
}

#[test]
fn a_key_taken_after_the_preview_is_reported_changed_and_nothing_is_overwritten() {
    let mut server = Server::new();
    server.faults.insert(
        2,
        Fault::Meddle(|server| {
            let mut item = Item::new(
                &id(700),
                "book",
                Some("import:book/shelf"),
                Some("111"),
                json!({ "title": "Dune, from someone else" })
                    .as_object()
                    .unwrap()
                    .clone(),
                Vec::new(),
                1,
            );
            item.edit("pages", json!(9));
            server.items.insert(item.id.clone(), item);
        }),
    );
    let report = run(
        plan("ISBN,Title\n111,Dune\n222,Emma\n", books(), shelf()).unwrap(),
        &mut server,
        0,
    );
    accounted(&report, 2);
    assert_eq!(
        (
            report.created,
            report.changed_since_preview.len(),
            report.failed.len()
        ),
        (1, 1, 0),
        "{report:?}"
    );
    assert_eq!(report.changed_since_preview[0].key.as_deref(), Some("111"));
    assert!(
        report.changed_since_preview[0]
            .note
            .contains("took its key"),
        "{}",
        report.changed_since_preview[0].note
    );
    assert!(!report.complete(), "{report:?}");
    assert_eq!(server.items.len(), 2, "no second item for the key");
    assert_eq!(
        book(&server, "111").properties["title"],
        json!("Dune, from someone else")
    );
}

#[test]
fn every_update_names_the_version_and_id_read_and_the_tags_it_replaces() {
    let mut server = Server::new();
    let held = shelved(&mut server, "111", "Dune", &["sf", "read"], "active");
    let report = run(
        plan(
            "ISBN,Title,Tags\n111,Dune Messiah,\"sf, classic\"\n",
            books(),
            shelf(),
        )
        .unwrap(),
        &mut server,
        0,
    );
    assert_eq!(report.updated, 1, "{report:?}");
    let sent = entry(&server, 0);
    assert_eq!(sent["id"], json!(held));
    assert_eq!(sent["version"], json!(1));
    assert_eq!(sent["tags"], json!(["sf", "classic"]));
    assert_eq!(sent["read_tags"], json!(["sf", "read"]));
    assert_eq!(book(&server, "111").tags, ["sf", "classic"]);

    // Tags the file leaves as they are are not sent, so nothing is read for them either.
    let report = run(
        plan(
            "ISBN,Title,Tags\n111,Dune,\"sf, classic\"\n",
            books(),
            shelf(),
        )
        .unwrap(),
        &mut server,
        100,
    );
    assert_eq!(report.updated, 1, "{report:?}");
    let sent = entry(&server, 0);
    assert!(
        sent.get("tags").is_none() && sent.get("read_tags").is_none(),
        "{sent}"
    );
}

#[test]
fn a_tag_added_after_the_preview_stops_a_tag_change_and_is_kept() {
    let mut server = Server::new();
    shelved(&mut server, "111", "Dune", &["sf"], "active");
    shelved(&mut server, "222", "Emma", &["classic"], "active");
    server.faults.insert(
        2,
        Fault::Meddle(|server| {
            for item in server
                .items
                .values_mut()
                .filter(|item| item.source_id.as_deref() == Some("111"))
            {
                item.tags.push("read".into());
            }
        }),
    );
    let report = run(
        plan(
            "ISBN,Title,Tags\n111,Dune,\"sf, classic\"\n222,Emma,\"classic, 19c\"\n",
            books(),
            shelf(),
        )
        .unwrap(),
        &mut server,
        0,
    );
    accounted(&report, 2);
    assert_eq!(
        (
            report.updated,
            report.changed_since_preview.len(),
            report.failed.len()
        ),
        (1, 1, 0),
        "{report:?}"
    );
    assert_eq!(report.changed_since_preview[0].key.as_deref(), Some("111"));
    assert_eq!(
        book(&server, "111").tags,
        ["sf", "read"],
        "the tag added meanwhile stays"
    );
    assert_eq!(book(&server, "222").tags, ["classic", "19c"]);
    assert!(!report.complete(), "{report:?}");
}

#[test]
fn an_item_removed_after_the_preview_is_reported_changed_not_failed() {
    let mut server = Server::new();
    shelved(&mut server, "111", "Dune", &[], "active");
    shelved(&mut server, "222", "Emma", &[], "active");
    server.faults.insert(
        2,
        Fault::Meddle(|server| {
            server
                .items
                .retain(|_, item| item.source_id.as_deref() != Some("111"));
        }),
    );
    let report = run(
        plan(
            "ISBN,Title\n111,Dune Messiah\n222,Persuasion\n",
            books(),
            shelf(),
        )
        .unwrap(),
        &mut server,
        0,
    );
    accounted(&report, 2);
    assert_eq!(
        (
            report.updated,
            report.changed_since_preview.len(),
            report.failed.len()
        ),
        (1, 1, 0),
        "{report:?}"
    );
    assert!(
        report.changed_since_preview[0].note.contains("removed"),
        "{}",
        report.changed_since_preview[0].note
    );
    assert!(
        server
            .items
            .values()
            .all(|item| item.source_id.as_deref() != Some("111"))
    );
    assert!(!report.complete(), "{report:?}");
}

#[test]
fn a_key_moved_to_another_item_after_the_preview_is_reported_changed_not_failed() {
    let mut server = Server::new();
    let moved = shelved(&mut server, "111", "Dune", &[], "active");
    shelved(&mut server, "222", "Emma", &[], "active");
    server.faults.insert(
        2,
        Fault::Meddle(|server| {
            // The item the preview read gives its key up, and another item takes it.
            for item in server.items.values_mut() {
                if item.source_id.as_deref() == Some("111") {
                    item.source_id = Some("111-old".into());
                }
            }
            let taker = Item::new(
                &id(701),
                "book",
                Some("import:book/shelf"),
                Some("111"),
                json!({ "title": "Dune, the new copy" })
                    .as_object()
                    .unwrap()
                    .clone(),
                Vec::new(),
                1,
            );
            server.items.insert(taker.id.clone(), taker);
        }),
    );
    let report = run(
        plan(
            "ISBN,Title\n111,Dune Messiah\n222,Persuasion\n",
            books(),
            shelf(),
        )
        .unwrap(),
        &mut server,
        0,
    );
    accounted(&report, 2);
    assert_eq!(
        (
            report.updated,
            report.changed_since_preview.len(),
            report.failed.len()
        ),
        (1, 1, 0),
        "{report:?}"
    );
    assert!(
        report.changed_since_preview[0]
            .note
            .contains("another item"),
        "{}",
        report.changed_since_preview[0].note
    );
    assert_eq!(server.items[&moved].properties["title"], json!("Dune"));
    assert_eq!(
        server.items[&id(701)].properties["title"],
        json!("Dune, the new copy")
    );
}

#[test]
fn a_number_spelt_another_way_after_the_read_is_not_a_change() {
    let mut server = Server::new();
    seed(&mut server, &[(1, json!({ "name": "Rioja", "price": 2 }))]);
    server.faults.insert(
        2,
        Fault::Meddle(|server| {
            for row in server.rows.get_mut(&rows_key()).unwrap() {
                row.values.insert("price".into(), json!(2.0));
            }
        }),
    );
    let report = run(
        plan("Name,Price\nRioja,5\n", cellar(), keyed("name")).unwrap(),
        &mut server,
        0,
    );
    assert_eq!(report.updated, 1, "{report:?}");
    assert!(report.changed_since_preview.is_empty(), "{report:?}");
    assert_eq!(
        server.posts().len(),
        1,
        "one batch, not a read and a resend"
    );
    assert_eq!(price_of(&server, "Rioja"), json!(5));
}

#[test]
fn a_wait_the_server_asks_for_up_to_five_minutes_is_waited_and_the_batch_sent_again() {
    let mut server = Server::new();
    seed(&mut server, &[(1, json!({ "name": "Rioja", "price": 2 }))]);
    server.faults.insert(2, Fault::Wait(429, 300));
    let report = run(
        plan("Name,Price\nRioja,5\n", cellar(), keyed("name")).unwrap(),
        &mut server,
        0,
    );
    assert!(report.complete(), "{report:?}");
    assert_eq!(price_of(&server, "Rioja"), json!(5));
    let waits: Vec<u64> = server
        .requests
        .iter()
        .map(|request| request.delay_secs)
        .collect();
    assert_eq!(waits, [0, 0, 300]);
}

#[test]
fn a_wait_past_five_minutes_stops_the_import_and_says_the_server_asked_for_it() {
    let mut server = Server::new();
    seed(&mut server, &[(1, json!({ "name": "Rioja", "price": 2 }))]);
    server.faults.insert(2, Fault::Wait(429, 301));
    let report = run(
        plan("Name,Price\nRioja,5\n", cellar(), keyed("name")).unwrap(),
        &mut server,
        0,
    );
    let stopped = report.stopped.as_deref().unwrap_or_default();
    assert!(
        stopped.contains("301 s") && stopped.contains("5 minutes"),
        "{stopped}"
    );
    assert!(!stopped.contains("kept asking"), "{stopped}");
    assert_eq!(
        server.requests.len(),
        2,
        "nothing was sent after the answer"
    );
    assert_eq!(price_of(&server, "Rioja"), json!(2));
    assert_eq!((report.updated, report.not_attempted), (0, 1), "{report:?}");
    assert!(report.failed.is_empty() && report.unsettled.is_empty());
    accounted(&report, 1);
}

#[test]
fn a_wait_past_five_minutes_while_reading_stops_before_anything_is_written() {
    let mut server = Server::new();
    seed(&mut server, &[(1, json!({ "name": "Rioja", "price": 2 }))]);
    server.faults.insert(1, Fault::Wait(503, 900));
    let report = run(
        plan("Name,Price\nRioja,5\n", cellar(), keyed("name")).unwrap(),
        &mut server,
        0,
    );
    let stopped = report.stopped.as_deref().unwrap_or_default();
    assert!(stopped.contains("900 s"), "{stopped}");
    assert_eq!(server.requests.len(), 1);
    assert!(server.posts().is_empty());
}

#[test]
fn a_wait_past_five_minutes_when_the_table_is_made_says_it_was_not_made() {
    let mut server = Server::new();
    let mut machine = previewed(new_table_import("Name,Price\nRioja,12\n"), 0);
    drive(&mut machine, &mut server);
    server
        .faults
        .insert(server.requests.len() + 1, Fault::Wait(429, 600));
    let mut step = machine.confirm();
    let report = loop {
        match step {
            crate::Step::Done(report) => break *report,
            crate::Step::Send(request) => step = machine.feed(server.handle(&request)),
        }
    };
    let stopped = report.stopped.as_deref().unwrap_or_default();
    assert!(
        stopped.contains("600 s") && stopped.contains("not made"),
        "{stopped}"
    );
    assert!(report.table.is_none());
    assert!(server.items.is_empty());
}

fn in_flight_every_time(server: &mut Server, from: usize, seconds: u64) {
    for request in from..from + 5 {
        server.faults.insert(request, Fault::InFlight(seconds));
    }
}

#[test]
fn a_key_still_in_flight_after_every_try_leaves_the_rows_unsettled_not_unwritten() {
    let mut server = Server::new();
    seed(&mut server, &[(1, json!({ "name": "Rioja", "price": 2 }))]);
    in_flight_every_time(&mut server, 2, 1);
    let report = run(
        plan("Name,Price\nRioja,5\n", cellar(), keyed("name")).unwrap(),
        &mut server,
        0,
    );
    assert_eq!(report.unsettled.len(), 1, "{report:?}");
    assert_eq!((report.updated, report.not_attempted), (0, 0), "{report:?}");
    let stopped = report.stopped.as_deref().unwrap_or_default();
    assert!(
        !stopped.contains("Nothing in the last batch was written"),
        "{stopped}"
    );
    assert!(!report.complete());
    accounted(&report, 1);
}

#[test]
fn a_wait_past_five_minutes_for_a_key_in_flight_leaves_the_rows_unsettled_not_unwritten() {
    let mut server = Server::new();
    seed(&mut server, &[(1, json!({ "name": "Rioja", "price": 2 }))]);
    server.faults.insert(2, Fault::InFlight(600));
    for request in 3..8 {
        server
            .faults
            .insert(request, Fault::Status(500, "unavailable"));
    }
    let report = run(
        plan("Name,Price\nRioja,5\n", cellar(), keyed("name")).unwrap(),
        &mut server,
        0,
    );
    assert_eq!(report.unsettled.len(), 1, "{report:?}");
    let stopped = report.stopped.as_deref().unwrap_or_default();
    assert!(
        !stopped.contains("Nothing in the last batch was written"),
        "{stopped}"
    );
    accounted(&report, 1);
}

fn made_id(server: &Server) -> String {
    server.requests[0].body.as_ref().unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn lose_reads(server: &mut Server, from: usize, count: usize) {
    for request in from..from + count {
        server
            .faults
            .insert(request, Fault::Status(500, "unavailable"));
    }
}

#[test]
fn a_table_whose_make_has_no_settled_answer_is_reported_as_maybe_made() {
    let mut server = Server::new();
    server.faults.insert(1, Fault::LoseAfter);
    lose_reads(&mut server, 2, 4);
    let report = run(new_table_import("Name\nRioja\n"), &mut server, 0);
    assert_eq!(report.table, None, "{report:?}");
    assert_eq!(report.table_maybe, Some(made_id(&server)), "{report:?}");
    assert_eq!(report.not_attempted, 1);
    accounted(&report, 1);

    // The witness: a make that was refused is known not made.
    let mut server = Server::new();
    server
        .faults
        .insert(1, Fault::Status(400, "validation_error"));
    let report = run(new_table_import("Name\nRioja\n"), &mut server, 0);
    assert_eq!((report.table, report.table_maybe), (None, None));
}

#[test]
fn a_table_make_that_waited_out_every_try_is_not_made_unless_an_earlier_send_may_have_landed() {
    let mut server = Server::new();
    for request in 1..=5 {
        server.faults.insert(request, Fault::Wait(429, 1));
    }
    let report = run(new_table_import("Name\nRioja\n"), &mut server, 0);
    assert_eq!((&report.table, &report.table_maybe), (&None, &None));
    assert!(server.items.is_empty());

    let mut server = Server::new();
    server.faults.insert(1, Fault::InFlight(1));
    for request in 2..=5 {
        server.faults.insert(request, Fault::Wait(429, 1));
    }
    let report = run(new_table_import("Name\nRioja\n"), &mut server, 0);
    assert_eq!(report.table_maybe, Some(made_id(&server)), "{report:?}");
    assert_eq!(report.table, None);

    let mut server = Server::new();
    server.faults.insert(1, Fault::Wait(429, 600));
    let report = run(new_table_import("Name\nRioja\n"), &mut server, 0);
    assert_eq!((&report.table, &report.table_maybe), (&None, &None));

    let mut server = Server::new();
    server.faults.insert(1, Fault::InFlight(600));
    let report = run(new_table_import("Name\nRioja\n"), &mut server, 0);
    assert_eq!(report.table_maybe, Some(made_id(&server)), "{report:?}");
}

#[test]
fn a_table_make_resent_after_a_404_is_still_maybe_made_and_keeps_its_key_and_id() {
    let mut server = Server::new();
    server.faults.insert(1, Fault::LoseBefore);
    server
        .faults
        .insert(3, Fault::Status(400, "validation_error"));
    let report = run(new_table_import("Name\nRioja\n"), &mut server, 0);
    assert_eq!(
        server.requests[1].method,
        Method::Get,
        "{:?}",
        server.requests
    );
    assert_eq!(server.requests[2].path, "/items");
    assert_eq!(server.requests[2].body, server.requests[0].body);
    assert_eq!(
        server.requests[2].idempotency_key,
        server.requests[0].idempotency_key
    );
    assert_eq!(report.table_maybe, Some(made_id(&server)), "{report:?}");

    let mut server = Server::new();
    server.faults.insert(1, Fault::LoseBefore);
    server.faults.insert(3, Fault::Wait(429, 600));
    let report = run(new_table_import("Name\nRioja\n"), &mut server, 0);
    assert_eq!(report.table_maybe, Some(made_id(&server)), "{report:?}");
}

#[test]
fn a_refusal_marfa_does_not_keep_after_a_key_was_in_flight_leaves_the_rows_unsettled() {
    let mut server = Server::new();
    server.faults.insert(2, Fault::InFlight(1));
    server.faults.insert(3, Fault::Status(403, "forbidden"));
    let report = run(
        plan("Name\nRioja\n", cellar(), Options::default()).unwrap(),
        &mut server,
        0,
    );
    assert!(report.failed.is_empty(), "{report:?}");
    assert_eq!(report.unsettled.len(), 1, "{report:?}");
    accounted(&report, 1);
}

#[test]
fn a_wait_after_a_key_was_in_flight_leaves_the_rows_unsettled_not_unwritten() {
    let mut server = Server::new();
    server.faults.insert(2, Fault::InFlight(1));
    for request in 3..=6 {
        server.faults.insert(request, Fault::Wait(429, 1));
    }
    let report = run(
        plan("Name\nRioja\n", cellar(), Options::default()).unwrap(),
        &mut server,
        0,
    );
    let stopped = report.stopped.as_deref().unwrap_or_default();
    assert!(!stopped.contains("was written"), "{stopped}");
    assert_eq!(report.unsettled.len(), 1, "{report:?}");
}

#[test]
fn a_write_whose_answer_was_lost_and_lands_after_the_resend_is_one_write_and_its_batch_is_kept() {
    let mut server = Server::new();
    server.faults.insert(2, Fault::LandLate);
    let report = run(
        plan(
            "Name,Price\nRioja,5\nFino,6\nCava,7\n",
            cellar(),
            keyed("name"),
        )
        .unwrap(),
        &mut server,
        0,
    );
    let posts = server.posts();
    assert_eq!(posts.len(), 2, "{:?}", server.requests);
    assert_eq!(posts[1].idempotency_key, posts[0].idempotency_key);
    assert_eq!(posts[1].body, posts[0].body);
    assert_eq!(server.rows[&rows_key()].len(), 3, "no row twice");
    assert_eq!((report.created, report.unchanged), (3, 0), "{report:?}");
    assert_eq!(report.undo.row_batches, ["batch-1"], "{report:?}");
    assert!(report.complete(), "{report:?}");
}

fn timed(server: &mut Server, isbn: &str, at: &str) {
    let id = shelved(server, isbn, "Dune", &[], "active");
    let item = server.items.remove(&id).unwrap().occurring(at);
    server.items.insert(id, item);
}

#[test]
fn a_created_item_carries_its_own_time_at_the_top_of_the_entry_and_not_as_a_property() {
    let mut server = Server::new();
    let report = run(
        plan(
            "ISBN,Title,occurred_at\n111,Dune,2026-10-03T09:30:00+01:00\n222,Emma,\n",
            books(),
            shelf(),
        )
        .unwrap(),
        &mut server,
        0,
    );
    assert_eq!((report.created, report.complete()), (2, true), "{report:?}");
    let dune = entry(&server, 0);
    assert_eq!(dune["occurred_at"], json!("2026-10-03T08:30:00.000Z"));
    assert!(dune["properties"].get("occurred_at").is_none());
    assert!(entry(&server, 1).get("occurred_at").is_none());
    assert_eq!(book(&server, "111").occurred_at, "2026-10-03T08:30:00.000Z");
    assert_eq!(book(&server, "222").occurred_at, "2026-10-03T09:30:00.000Z");
}

#[test]
fn an_item_whose_own_time_differs_is_changed_and_only_the_time_is_sent() {
    let mut server = Server::new();
    timed(&mut server, "111", "2026-10-03T09:30:00.000Z");
    let text = "ISBN,Title,occurred_at\n111,Dune,2026-10-04T09:30:00Z\n";
    let shown = preview(plan(text, books(), shelf()).unwrap(), &mut server).counts;
    assert_eq!((shown.changed, shown.unchanged), (1, 0));

    let report = run(plan(text, books(), shelf()).unwrap(), &mut server, 0);
    assert_eq!(report.updated, 1, "{report:?}");
    let sent = entry(&server, 0);
    assert_eq!(sent["occurred_at"], json!("2026-10-04T09:30:00.000Z"));
    assert_eq!(sent["properties"], json!({}));
    assert_eq!(book(&server, "111").occurred_at, "2026-10-04T09:30:00.000Z");
}

#[test]
fn the_same_instant_written_another_way_is_unchanged_and_sends_nothing() {
    for written in [
        "2026-10-03T09:30:00Z",
        "2026-10-03T09:30:00.000+00:00",
        "2026-10-03T10:30:00+01:00",
        "2026-10-03T09:30:00.0004Z",
        "2026-10-03T09:30Z",
    ] {
        let mut server = Server::new();
        timed(&mut server, "111", "2026-10-03T09:30:00.000Z");
        let text = format!("ISBN,Title,occurred_at\n111,Dune,{written}\n");
        let shown = preview(plan(&text, books(), shelf()).unwrap(), &mut server).counts;
        assert_eq!((shown.unchanged, shown.changed), (1, 0), "{written}");
        let report = run(plan(&text, books(), shelf()).unwrap(), &mut server, 0);
        assert_eq!(report.unchanged, 1, "{written}: {report:?}");
        assert!(server.posts().is_empty(), "{written}");
    }
}

#[test]
fn a_blank_own_time_leaves_the_stored_time_under_skip_and_under_clear() {
    for clear in [false, true] {
        let mut server = Server::new();
        timed(&mut server, "111", "2026-10-03T09:30:00.000Z");
        let item_id = server.items.keys().next().cloned().unwrap();
        server
            .items
            .get_mut(&item_id)
            .unwrap()
            .edit("pages", json!(412));
        let options = Options { clear, ..shelf() };
        let report = run(
            plan(
                "ISBN,Title,Pages,occurred_at\n111,Dune,,\n",
                books(),
                options,
            )
            .unwrap(),
            &mut server,
            0,
        );
        let dune = book(&server, "111");
        assert_eq!(
            dune.occurred_at, "2026-10-03T09:30:00.000Z",
            "clear: {clear}"
        );
        if clear {
            assert_eq!(report.updated, 1, "{report:?}");
            assert!(entry(&server, 0).get("occurred_at").is_none());
            assert!(dune.properties.get("pages").is_none_or(Value::is_null));
        } else {
            assert_eq!(report.unchanged, 1, "{report:?}");
            assert_eq!(dune.properties["pages"], json!(412));
        }
    }
}

#[test]
fn a_change_to_a_property_and_to_the_own_time_goes_in_one_entry() {
    let mut server = Server::new();
    timed(&mut server, "111", "2026-10-03T09:30:00.000Z");
    let report = run(
        plan(
            "ISBN,Title,occurred_at\n111,Dune Messiah,2027-01-02T00:00:00Z\n",
            books(),
            shelf(),
        )
        .unwrap(),
        &mut server,
        0,
    );
    assert_eq!(report.updated, 1, "{report:?}");
    let sent = entry(&server, 0);
    assert_eq!(sent["properties"], json!({ "title": "Dune Messiah" }));
    assert_eq!(sent["occurred_at"], json!("2027-01-02T00:00:00.000Z"));
}

#[test]
fn an_own_time_set_after_the_preview_stops_a_time_change_and_is_kept() {
    let mut server = Server::new();
    timed(&mut server, "111", "2026-10-03T09:30:00.000Z");
    server.faults.insert(
        2,
        Fault::Meddle(|server| {
            for item in server.items.values_mut() {
                item.retime("2026-11-01T00:00:00.000Z");
            }
        }),
    );
    let report = run(
        plan(
            "ISBN,Title,occurred_at\n111,Dune,2026-12-01T00:00:00Z\n",
            books(),
            shelf(),
        )
        .unwrap(),
        &mut server,
        0,
    );
    accounted(&report, 1);
    assert_eq!(
        (
            report.updated,
            report.changed_since_preview.len(),
            report.failed.len()
        ),
        (0, 1, 0),
        "{report:?}"
    );
    assert_eq!(report.changed_since_preview[0].key.as_deref(), Some("111"));
    let dune = book(&server, "111");
    assert_eq!(dune.occurred_at, "2026-11-01T00:00:00.000Z");
    assert_eq!(dune.version, 2);
    assert!(!report.complete(), "{report:?}");
}

#[test]
fn an_own_time_set_after_the_preview_stays_when_the_file_keeps_the_time_it_read() {
    let mut server = Server::new();
    timed(&mut server, "111", "2026-10-03T09:30:00.000Z");
    server.faults.insert(
        2,
        Fault::Meddle(|server| {
            for item in server.items.values_mut() {
                item.retime("2026-11-01T00:00:00.000Z");
            }
        }),
    );
    let report = run(
        plan(
            "ISBN,Title,occurred_at\n111,Dune Messiah,2026-10-03T09:30:00Z\n",
            books(),
            shelf(),
        )
        .unwrap(),
        &mut server,
        0,
    );
    accounted(&report, 1);
    assert_eq!(
        (report.updated, report.changed_since_preview.len()),
        (1, 0),
        "{report:?}"
    );
    assert!(entry(&server, 0).get("occurred_at").is_none());
    let dune = book(&server, "111");
    assert_eq!(dune.properties["title"], json!("Dune Messiah"));
    assert_eq!(dune.occurred_at, "2026-11-01T00:00:00.000Z");
    assert!(report.complete(), "{report:?}");
}

#[test]
fn an_own_time_set_after_the_preview_to_the_files_time_is_still_a_change_since_the_preview() {
    let mut server = Server::new();
    timed(&mut server, "111", "2026-10-03T09:30:00.000Z");
    server.faults.insert(
        2,
        Fault::Meddle(|server| {
            for item in server.items.values_mut() {
                item.retime("2026-12-01T00:00:00.000Z");
            }
        }),
    );
    let report = run(
        plan(
            "ISBN,Title,occurred_at\n111,Dune,2026-12-01T00:00:00Z\n",
            books(),
            shelf(),
        )
        .unwrap(),
        &mut server,
        0,
    );
    accounted(&report, 1);
    assert_eq!(
        (
            report.updated,
            report.changed_since_preview.len(),
            report.failed.len()
        ),
        (0, 1, 0),
        "{report:?}"
    );
    assert_eq!(report.changed_since_preview[0].key.as_deref(), Some("111"));
    let dune = book(&server, "111");
    assert_eq!(
        (dune.occurred_at.as_str(), dune.version),
        ("2026-12-01T00:00:00.000Z", 2)
    );
    assert!(!report.complete(), "{report:?}");
}

#[test]
fn a_property_set_after_the_preview_to_the_files_value_is_still_a_change_since_the_preview() {
    let mut server = Server::new();
    shelved(&mut server, "111", "Dune", &[], "active");
    server.faults.insert(
        2,
        Fault::Meddle(|server| {
            for item in server.items.values_mut() {
                item.edit("title", json!("Dune Messiah"));
            }
        }),
    );
    let report = run(
        plan("ISBN,Title\n111,Dune Messiah\n", books(), shelf()).unwrap(),
        &mut server,
        0,
    );
    accounted(&report, 1);
    assert_eq!(
        (
            report.updated,
            report.changed_since_preview.len(),
            report.failed.len()
        ),
        (0, 1, 0),
        "{report:?}"
    );
    assert_eq!(report.changed_since_preview[0].key.as_deref(), Some("111"));
    let dune = book(&server, "111");
    assert_eq!(dune.properties["title"], json!("Dune Messiah"));
    assert_eq!(dune.version, 2);
    assert!(!report.complete(), "{report:?}");
}

#[test]
fn a_key_that_matches_many_stored_rows_is_refused_with_a_short_message() {
    const KEYS: u64 = 20;
    const MATCHED: u64 = 100;
    let mut server = Server::new();
    let stored: Vec<(u64, Value)> = (0..KEYS * MATCHED)
        .map(|n| (n + 1, json!({ "name": format!("k{}", n % KEYS) })))
        .collect();
    seed(&mut server, &stored);
    let mut text = String::from("Name,Vintage\n");
    for key in 0..KEYS {
        text.push_str(&format!("k{key},2019\n"));
    }
    let preview = preview(plan(&text, cellar(), keyed("name")).unwrap(), &mut server);
    assert_eq!(preview.counts.refused, KEYS as usize);
    for record in &preview.records {
        let crate::import::Outcome::Refused(reasons) = &record.outcome else {
            panic!("{:?}", record.outcome);
        };
        let message = reasons[0].message.as_ref();
        assert!(message.len() < 300, "{message}");
        assert!(
            message.ends_with(&format!(
                ", and {} more. Match on something unique.",
                MATCHED - 5
            )),
            "{message}"
        );
    }
    let crate::import::Outcome::Refused(first) = &preview.records[0].outcome else {
        unreachable!()
    };
    assert!(
        first[0].message.starts_with(&format!(
            "The key \"k0\" matches {MATCHED} rows or items: {}, ",
            id(1)
        )),
        "{}",
        first[0].message
    );
}

#[test]
fn a_read_asks_for_less_until_each_answer_fits() {
    let asked = |server: &Server| -> Vec<String> {
        let limit = |request: &crate::Request| request.query[0].clone();
        server
            .requests
            .iter()
            .filter(|request| request.method == Method::Get)
            .map(limit)
            .map(|(name, value)| format!("{name}={value}"))
            .collect()
    };
    let mut server = Server::new();
    seed(&mut server, &[(1, json!({ "name": "Rioja", "price": 1 }))]);
    server.faults.insert(1, Fault::TooLarge);
    server.faults.insert(2, Fault::TooLarge);
    let import = || plan("Name,Price\nRioja,10\n", cellar(), keyed("name")).unwrap();
    let report = run(import(), &mut server, 0);
    assert!(report.complete(), "{report:?}");
    assert_eq!(report.updated, 1);
    assert_eq!(asked(&server), ["limit=100", "limit=25", "limit=6"]);

    // One row alone that is too large ends the import before it writes.
    let mut server = Server::new();
    seed(&mut server, &[(1, json!({ "name": "Rioja", "price": 1 }))]);
    server
        .faults
        .extend((1..=4).map(|at| (at, Fault::TooLarge)));
    let report = run(import(), &mut server, 0);
    assert_eq!(asked(&server).last().unwrap(), "limit=1");
    assert_eq!((report.not_attempted, server.posts().len()), (1, 0));
    assert!(report.stopped.unwrap().contains("too large to read"));
}

#[test]
fn an_item_too_large_to_compare_refuses_its_own_record_and_no_other_item_stops_an_import() {
    for by_id in [false, true] {
        let mut server = Server::new();
        server.most_values = Some(60);
        for (isbn, title) in [
            ("000", "Ada"),
            ("111", "Dune"),
            ("222", "Emma"),
            ("333", "Ulysses"),
        ] {
            shelved(&mut server, isbn, title, &[], "active");
        }
        // One the file names, and one it does not.
        for isbn in ["000", "222"] {
            let large = book(&server, isbn).id.clone();
            let track = json!(vec![0; 100]);
            let item = server.items.get_mut(&large).unwrap();
            item.properties.insert("track".into(), track);
        }
        let named = |isbn: &str| {
            if by_id {
                book(&server, isbn).id.clone()
            } else {
                isbn.to_string()
            }
        };
        let (header, options) = if by_id {
            let options = Options {
                key: None,
                match_id: Some("ID".into()),
                ..shelf()
            };
            ("ID", options)
        } else {
            ("ISBN", shelf())
        };
        let key = named("222");
        let text = format!(
            "{header},Title\n{},Dune II\n{key},Emma II\n{},Ulysses II\n",
            named("111"),
            named("333")
        );
        let report = run(plan(&text, books(), options).unwrap(), &mut server, 0);
        assert_eq!(report.stopped, None);
        assert_eq!((report.updated, report.refused.len()), (2, 1), "{report:?}");
        assert_eq!(
            report.refused[0].reasons[0].to_string(),
            format!(
                "The item that Marfa holds under the key \"{key}\" is too large to compare with the file, so an import leaves it as it is."
            )
        );
        let title = |isbn: &str| book(&server, isbn).properties["title"].clone();
        assert_eq!(
            (title("111"), title("222"), title("333")),
            (json!("Dune II"), json!("Emma"), json!("Ulysses II"))
        );
    }
}

#[test]
fn an_item_too_large_to_compare_that_is_in_the_bin_is_refused_as_such() {
    let mut server = Server::new();
    server.most_values = Some(60);
    shelved(&mut server, "111", "Dune", &[], "trashed");
    let large = book(&server, "111").id.clone();
    let item = server.items.get_mut(&large).unwrap();
    item.properties.insert("track".into(), json!(vec![0; 100]));
    let text = "ISBN,Title\n111,Dune II\n";
    let report = run(plan(text, books(), shelf()).unwrap(), &mut server, 0);
    let reason = report.refused[0].reasons[0].to_string();
    assert!(reason.contains("is in the bin"), "{reason}");
}

#[test]
fn only_the_rows_a_file_names_are_kept_with_only_the_columns_it_changes() {
    let mut server = Server::new();
    let long = "n".repeat(50_000);
    let rows: Vec<(u64, Value)> = (0..50)
        .map(|at| {
            (
                at,
                json!({ "name": format!("Wine {at}"), "price": 1, "note": long }),
            )
        })
        .collect();
    seed(&mut server, &rows);
    let import = plan("Name,Price\nWine 7,2\n", cellar(), keyed("name")).unwrap();
    let file = import.room.spent;
    let mut machine = Machine::with_ids(import, true, Box::new(Counter(0)));
    let report = drive(&mut machine, &mut server);
    assert_eq!((report.updated, report.complete()), (1, true), "{report:?}");
    assert!(
        machine.held() - file < 1000,
        "{} bytes",
        machine.held() - file
    );
}

#[test]
fn a_table_column_named_as_an_items_own_field_is_compared_as_a_column() {
    let columns = json!({ "name": { "type": "string" }, "tags": { "type": "array" } });
    let target = || Target::Rows {
        item: CELLAR.into(),
        table: "wines".into(),
        columns: columns.as_object().cloned().unwrap(),
    };
    let mut server = Server::new();
    seed(
        &mut server,
        &[
            (1, json!({ "name": "Rioja", "tags": ["a"] })),
            (2, json!({ "name": "Fino", "tags": ["a"] })),
        ],
    );
    server.faults.insert(
        2,
        Fault::Meddle(|server| {
            server.rows.get_mut(&rows_key()).unwrap()[1]
                .values
                .insert("tags".into(), json!(["b"]));
        }),
    );
    let text = "Name,Tags\nRioja,\"[\"\"c\"\"]\"\nFino,\"[\"\"c\"\"]\"\n";
    let report = run(plan(text, target(), keyed("name")).unwrap(), &mut server, 0);
    assert_eq!(report.updated, 1, "{report:?}");
    assert_eq!(report.changed_since_preview[0].key.as_deref(), Some("Fino"));
    let tags = |at: usize| server.rows[&rows_key()][at].values["tags"].clone();
    assert_eq!((tags(0), tags(1)), (json!(["c"]), json!(["b"])));
}

#[test]
fn a_long_reason_is_cut_shorter_once_the_reasons_held_fill_the_lists() {
    let mut failures = crate::run::Failures::default();
    let reason = |at: usize| format!("{at:->NOTE$}");
    let fitting = LISTED_BYTES / NOTE + 1;
    for at in 0..fitting {
        assert_eq!(failures.note(&reason(at)).chars().count(), NOTE);
    }
    assert_eq!(failures.note(&reason(fitting)).chars().count(), SHOWN + 1);
}

#[test]
fn an_import_into_a_new_table_saves_only_the_refused_rows_that_a_report_lists() {
    let text: String = std::iter::once("Wine,Vintage\nRioja,2019\n".to_string())
        .chain((0..3 * LISTED).map(|n| format!("W{n},soon\n")))
        .collect();
    let options = Options {
        kinds: [("Vintage".to_string(), "number".to_string())].into(),
        ..Options::default()
    };
    let table = Target::NewTable {
        title: "Cellar".into(),
    };
    let import = plan(&text, table, options).unwrap();
    let mut server = Server::new();
    let mut machine = Machine::with_ids(import, true, Box::new(Counter(0)));
    let mut step = machine.start();
    let mut saves = Vec::new();
    while let Step::Send(request) = step {
        if !request.reads() {
            saves.push(machine.progress().records.len());
        }
        step = machine.feed(server.handle(&request));
    }
    assert_eq!(saves, [0, LISTED + 1], "the table, then its one row");
}
