use marfa_rules::schema::{OWN_COLUMNS, OWN_TABLE, OWN_TABLE_TYPE};
use serde_json::{Value, json};

use super::server::{Fault, Item, Row, Server};
use super::*;
use crate::{MAX_ROW_BATCH_BYTES, Method, Report};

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
        report.total(),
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
fn a_lost_answer_is_settled_by_a_read_never_resent_blindly() {
    let text = "Name,Price\nRioja,1\nFino,2\nCava,3\n";
    // Written, answer lost: the read finds the rows, so nothing is sent again.
    let mut saved = Server::new();
    saved.faults.insert(2, Fault::LoseAfter);
    let report = run(plan(text, cellar(), keyed("name")).unwrap(), &mut saved, 0);
    assert!(report.complete(), "{report:?}");
    assert_eq!(report.created, 3);
    assert_eq!(saved.posts().len(), 1);
    assert_eq!(saved.requests[2].method, Method::Get);

    // Not written, answer lost: the read finds nothing, so the same operations go again.
    let mut unsaved = Server::new();
    unsaved.faults.insert(2, Fault::LoseBefore);
    let report = run(
        plan(text, cellar(), keyed("name")).unwrap(),
        &mut unsaved,
        0,
    );
    assert!(report.complete(), "{report:?}");
    assert_eq!(report.created, 3);
    let posts = unsaved.posts();
    assert_eq!(posts.len(), 2);
    assert_eq!(ops(posts[0]), ops(posts[1]), "the same ids are sent again");
    assert_eq!(unsaved.rows[&rows_key()].len(), 3);
}

#[test]
fn a_refusal_stops_the_import_and_the_report_stays_true() {
    let text: String = std::iter::once("Name\n".to_string())
        .chain((0..1001).map(|n| format!("Wine {n}\n")))
        .collect();
    let mut server = Server::new();
    server.faults.insert(1, Fault::Status(403, "forbidden"));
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
    assert_eq!(dune.source.as_deref(), Some("import:shelf"));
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
                item.properties.insert("title".into(), json!("Emma, 1815"));
                item.version += 1;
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
