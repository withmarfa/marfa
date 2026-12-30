use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{Map, Value, json};

use super::server::{Fault, Item, Server, Sizes, drive_on, holds};
use super::*;
use crate::import::LISTED;
use crate::link::{FieldNames, LinkAction, LinkBy, Name};
use crate::{Answer, Link, Method, Registry, Report, Step, link_specs, resolve_links};

const MARK: &str = "import:contact/crm";
const WORKS_AT: &str = "works-at";

fn contacts() -> Target {
    let Value::Object(fields) = json!({ "title": { "type": "string" } }) else {
        unreachable!()
    };
    Target::Items {
        type_id: "contact".into(),
        fields,
    }
}

fn company(by: LinkBy, one_from: bool) -> Link {
    let types: BTreeSet<String> = ["company".to_string()].into();
    Link {
        header: "Company".into(),
        edge_type: WORKS_AT.into(),
        type_id: "company".into(),
        by,
        within: types.clone(),
        admitted: types,
        one_from,
        one_to: false,
    }
}

fn linking(link: Link) -> Options {
    Options {
        name: "crm".into(),
        key: Some("id".into()),
        links: vec![link],
        ..Options::default()
    }
}

fn titled(one_from: bool) -> Options {
    linking(company(LinkBy::Title, one_from))
}

fn object(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

fn companies(server: &mut Server, titles: &[&str]) -> Vec<String> {
    titles
        .iter()
        .enumerate()
        .map(|(at, title)| {
            let id = format!("01900000-0000-7000-8000-0000000c{at:04x}");
            let domain = format!("{}.example", title.to_lowercase());
            server.items.insert(
                id.clone(),
                Item::new(
                    &id,
                    "company",
                    Some("import:company/list"),
                    Some(&format!("K{at}")),
                    object(json!({ "title": title, "domain": domain })),
                    Vec::new(),
                    1,
                ),
            );
            id
        })
        .collect()
}

fn contact(server: &Server, key: &str) -> String {
    server
        .items
        .values()
        .find(|item| item.source_id.as_deref() == Some(key) && item.type_id == "contact")
        .unwrap()
        .id
        .clone()
}

fn import(server: &mut Server, text: &str, options: Options, from: u64) -> Report {
    run(plan(text, contacts(), options).unwrap(), server, from)
}

fn refusals(preview: &Preview) -> Vec<String> {
    preview
        .records
        .iter()
        .filter_map(|record| match &record.outcome {
            crate::import::Outcome::Refused(reasons) => Some(reasons[0].to_string()),
            _ => None,
        })
        .collect()
}

const TWO: &str = "id,Title,Company\n1,Ada,Acme\n2,Grace,acme \n";

#[test]
fn each_record_is_linked_to_the_item_its_cell_names_and_a_second_run_changes_nothing() {
    let mut server = Server::new();
    let ids = companies(&mut server, &["Acme", "Globex"]);
    let first = import(&mut server, TWO, titled(false), 0);
    assert!(first.complete(), "{first:?}");
    assert_eq!((first.created, first.undo.added_links.len()), (2, 2));
    for key in ["1", "2"] {
        let from = contact(&server, key);
        assert!(
            server.links().contains(&(&from, WORKS_AT, &ids[0])),
            "{:?}",
            server.links()
        );
    }
    let edge = server.edges.values().next().unwrap();
    assert_eq!(edge.properties["import_source"], json!(MARK));
    let asked = |path: &str| server.requests.iter().filter(|r| r.path == path).count();
    assert_eq!(asked("/items/titles"), 1, "one read for both names");
    assert_eq!(asked("/edges/bulk"), 1, "one page for both links");

    let writes = server.posts().len();
    let second = import(&mut server, TWO, titled(false), 100);
    assert!(second.complete(), "{second:?}");
    assert_eq!((second.unchanged, second.updated), (2, 0), "{second:?}");
    assert_eq!(server.posts().len(), writes, "nothing is written");
}

#[test]
fn a_name_that_finds_none_or_several_refuses_the_record_in_the_preview() {
    let mut server = Server::new();
    companies(&mut server, &["Acme", "Acme"]);
    let preview = preview(
        plan(
            "id,Title,Company\n1,Ada,Acme\n2,Grace,Initech\n3,Mary,\n",
            contacts(),
            titled(false),
        )
        .unwrap(),
        &mut server,
    );
    let refused = refusals(&preview);
    assert_eq!(refused.len(), 2, "{preview:?}");
    assert!(refused[0].contains("finds 2 items"), "{refused:?}");
    assert!(
        refused[1].contains("finds no company titled \"Initech\""),
        "{refused:?}"
    );
    assert_eq!(preview.counts.new, 1, "a blank cell links nothing");
    assert!(server.posts().is_empty());
}

#[test]
fn a_cell_can_name_a_field_or_a_source_id() {
    let field = LinkBy::Field {
        name: "domain".into(),
        definition: json!({ "type": "string" }),
    };
    let source = LinkBy::Source {
        source: "import:company/list".into(),
    };
    for (by, cell) in [(field, "globex.example"), (source, "K1")] {
        let mut server = Server::new();
        let ids = companies(&mut server, &["Acme", "Globex"]);
        let text = format!("id,Title,Company\n1,Ada,{cell}\n");
        let report = import(&mut server, &text, linking(company(by, false)), 0);
        assert!(report.complete(), "{report:?}");
        let from = contact(&server, "1");
        assert_eq!(server.links(), [(from.as_str(), WORKS_AT, ids[1].as_str())]);
    }
}

fn by_domain() -> Link {
    let by = LinkBy::Field {
        name: "domain".into(),
        definition: json!({ "type": "string" }),
    };
    company(by, false)
}

#[test]
fn a_field_lookup_asks_for_thousands_of_names_in_one_read_of_their_type() {
    let mut server = Server::new();
    let titles: Vec<String> = (0..1500).map(|n| format!("C{n}")).collect();
    let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
    companies(&mut server, &titles);
    server.page = 500;
    let text: String = std::iter::once("id,Title,Company\n".to_string())
        .chain((0..1500).map(|n| format!("{n},P{n},c{n}.example\n")))
        .collect();
    let report = import(&mut server, &text, linking(by_domain()), 0);
    assert!(report.complete(), "{report:?}");
    assert_eq!(server.edges.len(), 1500);
    let asked = server.requests.iter().filter(|r| r.among.is_some());
    let begun = asked.filter(|r| r.query.iter().all(|(name, _)| name != "cursor"));
    assert_eq!(begun.count(), 1, "each read of a type starts one pass");
}

#[test]
fn a_page_of_names_finds_what_each_name_finds_alone() {
    let values = [
        json!("a"),
        json!("A"),
        json!("5"),
        json!(5),
        json!(5.0),
        json!(-0.0),
        json!(0),
        json!(1e21),
        json!(9_007_199_254_740_993_i64),
        json!(9_007_199_254_740_992.0),
        json!(u64::MAX),
        json!(true),
        json!(1),
        json!("true"),
        json!("2026-05-05"),
        json!("2026-05-05T00:00:00Z"),
        json!("2026-05-05T01:00:00+01:00"),
        json!("2026-05-05T00:00Z"),
        json!("2026-02-31T00:00:00Z"),
    ];
    let mut held = values.to_vec();
    held.push(json!(values));
    held.extend([
        json!(["a", "a", 5]),
        json!([["a"], { "a": 1 }]),
        json!({ "a": 1 }),
        json!(null),
    ]);
    let name = |value: &Value| Name {
        text: value.to_string().into(),
        value: (!value.is_string()).then(|| Box::new(value.clone())),
    };
    // A text is its own name, so each is told from a number that reads the same.
    let named = |value: &Value| match value {
        Value::String(text) => Name {
            text: text.as_str().into(),
            value: None,
        },
        _ => name(value),
    };
    let mut found_any = 0;
    for datetime in [false, true] {
        let names = FieldNames::of("f", values.iter().map(named).collect(), datetime);
        for property in &held {
            let found: Vec<&str> = names.held_by(property).map(|text| &**text).collect();
            let alone: Vec<Arc<str>> = values
                .iter()
                .filter(|value| holds(property, value, datetime))
                .map(|value| named(value).text)
                .collect();
            found_any += alone.len();
            assert_eq!(
                found,
                alone.iter().map(|text| &**text).collect::<Vec<_>>(),
                "{property} with datetime {datetime}"
            );
        }
    }
    assert!(found_any > 2 * values.len());
}

fn moved(server: &mut Server, count: usize, options: fn(bool) -> Options) -> Vec<usize> {
    companies(server, &["Acme", "Globex"]);
    server.page = 500;
    let file = |name: &str| -> String {
        std::iter::once("id,Title,Company\n".to_string())
            .chain((0..count).map(|n| format!("{n:04},P,{name}\n")))
            .collect()
    };
    import(server, &file("Acme"), options(true), 0);
    let again = plan(&file("Globex"), contacts(), options(true)).unwrap();
    let mut machine = Machine::with_ids(again, true, Box::new(Counter(10_000)));
    let mut step = machine.start();
    let mut saves = Vec::new();
    loop {
        match step {
            Step::Done(report) => {
                assert_eq!(report.undo.moved_links.len(), count, "{report:?}");
                return saves;
            }
            Step::Send(request) => {
                if !request.reads() {
                    let progress = machine.progress();
                    let said: usize = progress
                        .records
                        .iter()
                        .map(|(_, said)| said.as_ref().map_or(0, |said| said.to_string().len()))
                        .sum();
                    saves.push(progress.report.to_string().len() + said);
                }
                step = machine.feed(server.handle(&request));
            }
        }
    }
}

#[test]
fn a_changed_link_is_saved_in_as_many_bytes_however_many_went_before_it() {
    let saves = moved(&mut Server::new(), 600, titled);
    assert_eq!(saves.len(), 600);
    // The second save is the first that holds a link that was written, and the counts have a digit more or two.
    assert!(saves[599] <= saves[1] + 8, "{} to {}", saves[1], saves[599]);
}

// Every write is held to what is saved before it, in `drive_on`.
#[test]
fn what_is_saved_in_steps_is_the_report_whatever_a_file_holds_and_whichever_writes_fail() {
    let mut seed = 7_u64;
    let mut next = |below: usize| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as usize % below
    };
    let names = ["Acme", "Globex", "Initech", "Umbrella", "Nowhere", ""];
    let two_links = |one_from: bool| {
        let mut former = company(LinkBy::Title, one_from);
        former.header = "Former".into();
        former.edge_type = "worked-at".into();
        let mut options = titled(one_from);
        options.links.push(former);
        options
    };
    let mut seen = [0_usize; 6];
    for round in 0..400_u64 {
        let mut server = Server::new();
        companies(&mut server, &["Acme", "Globex", "Initech", "Umbrella"]);
        let one_from = next(2) == 0;
        let count = 1 + next(12);
        let mut file = |skipped: usize| -> String {
            let mut text = "id,Title,Company,Former\n".to_string();
            for n in 0..count {
                if next(8) >= skipped {
                    let (now, former) = (names[next(names.len())], names[next(names.len())]);
                    text += &format!("{n},P{},{now},{former}\n", next(2));
                }
            }
            text
        };
        let (first, second) = (file(1), file(0));
        import(&mut server, &first, two_links(one_from), 0);
        let mut options = two_links(one_from);
        options.clear = next(2) == 0;
        let import = plan(&second, contacts(), options).unwrap();
        let records = import.len();
        let mut machine = Machine::with_ids(import, false, Box::new(Counter(1_000 * (round + 1))));
        drive(&mut machine, &mut server);
        if next(2) == 0 {
            server.sizes = Some(Sizes {
                bulk: 600 + next(2000),
                plain: 300 + next(1500),
                said: next(2) == 0,
            });
        }
        for _ in 0..next(5) {
            let fault = match next(8) {
                0 => Fault::LoseBefore,
                1 => Fault::LoseAfter,
                2 => Fault::Status(409, "version_conflict"),
                3 => Fault::Status(404, "edge_not_found"),
                4 => Fault::Status(400, "validation_error"),
                5 => Fault::UnknownWritten,
                6 => Fault::Wait(429, 1),
                _ => Fault::Meddle(|server| {
                    server
                        .items
                        .retain(|_, item| item.properties.get("title") != Some(&json!("Globex")));
                    for edge in server.edges.values_mut().take(1) {
                        edge.version += 1;
                    }
                }),
            };
            server
                .faults
                .insert(server.requests.len() + 1 + next(8), fault);
        }
        if next(4) == 0 {
            // More lost answers than the import sends a write again for.
            let from = server.requests.len() + 1 + next(8);
            let lost = (from..from + 6).map(|at| (at, Fault::LoseBefore));
            server.faults.extend(lost);
        }
        let step = machine.confirm();
        let report = drive_on(&mut machine, &mut server, step);
        assert_eq!(total(&report), records, "round {round}: {report:?}");
        for link in &report.undo.moved_links {
            let held = &server.edges[&*link.edge];
            assert_eq!(*held.to, *link.to, "round {round}");
        }
        for (seen, count) in seen.iter_mut().zip([
            report.undo.added_links.len(),
            report.undo.moved_links.len(),
            report.undo.removed_links.len(),
            report.links_not_written.len(),
            report.unsettled.len(),
            report.failed.len() + report.changed_since_preview.len(),
        ]) {
            *seen += count;
        }
    }
    assert!(seen.iter().all(|count| *count > 20), "{seen:?}");
}

#[test]
fn a_changed_name_moves_or_replaces_the_imports_link_and_leaves_a_persons() {
    for one_from in [true, false] {
        let mut server = Server::new();
        let ids = companies(&mut server, &["Acme", "Globex", "Initech"]);
        import(
            &mut server,
            "id,Title,Company\n1,Ada,Acme\n",
            titled(one_from),
            0,
        );
        let ada = contact(&server, "1");
        let made = server.edges.keys().next().unwrap().clone();
        if !one_from {
            server.link("hand", WORKS_AT, &ada, &ids[2], None);
        }
        let report = import(
            &mut server,
            "id,Title,Company\n1,Ada,Globex\n",
            titled(one_from),
            100,
        );
        assert!(report.complete(), "{report:?}");
        assert_eq!(report.updated, 1);
        assert!(report.undo.changed_items.is_empty(), "only a link changed");
        if one_from {
            assert_eq!(report.undo.moved_links.len(), 1, "{report:?}");
            assert_eq!(server.links(), [(ada.as_str(), WORKS_AT, ids[1].as_str())]);
            assert!(server.edges.contains_key(&made), "the edge keeps its id");
        } else {
            assert_eq!(report.undo.added_links.len(), 1, "{report:?}");
            assert_eq!(report.undo.removed_links.len(), 1, "{report:?}");
            assert_eq!(
                server.links(),
                [
                    (ada.as_str(), WORKS_AT, ids[1].as_str()),
                    (ada.as_str(), WORKS_AT, ids[2].as_str())
                ]
            );
        }
    }
}

#[test]
fn a_blank_cell_removes_the_imports_link_only_under_clear() {
    let mut server = Server::new();
    let ids = companies(&mut server, &["Acme", "Globex"]);
    import(
        &mut server,
        "id,Title,Company\n1,Ada,Acme\n",
        titled(false),
        0,
    );
    let ada = contact(&server, "1");
    server.link("hand", WORKS_AT, &ada, &ids[1], None);
    let blank = "id,Title,Company\n1,Ada,\n";
    let kept = import(&mut server, blank, titled(false), 100);
    assert_eq!((kept.unchanged, server.edges.len()), (1, 2), "{kept:?}");

    let mut options = titled(false);
    options.clear = true;
    let cleared = import(&mut server, blank, options, 200);
    assert!(cleared.complete(), "{cleared:?}");
    assert_eq!(cleared.undo.removed_links.len(), 1, "{cleared:?}");
    assert_eq!(server.links(), [(ada.as_str(), WORKS_AT, ids[1].as_str())]);
}

#[test]
fn a_link_of_a_persons_where_an_item_holds_one_refuses_another() {
    let mut server = Server::new();
    let ids = companies(&mut server, &["Acme", "Globex"]);
    import(&mut server, "id,Title,Company\n1,Ada,\n", titled(true), 0);
    let ada = contact(&server, "1");
    server.link("hand", WORKS_AT, &ada, &ids[0], None);
    let preview = preview(
        plan("id,Title,Company\n1,Ada,Globex\n", contacts(), titled(true)).unwrap(),
        &mut server,
    );
    assert!(
        refusals(&preview)[0].contains("did not write"),
        "{preview:?}"
    );
}

#[test]
fn links_past_the_first_page_of_a_block_are_still_seen() {
    let mut server = Server::new();
    server.page = 1;
    let ids = companies(&mut server, &["Acme", "Globex", "Initech"]);
    import(
        &mut server,
        "id,Title,Company\n1,Ada,Acme\n",
        titled(false),
        0,
    );
    let ada = contact(&server, "1");
    // Sorted before the import's edge, so the import's own is on a later page.
    server.link("0", WORKS_AT, &ada, &ids[2], None);
    let report = import(
        &mut server,
        "id,Title,Company\n1,Ada,Globex\n",
        titled(false),
        100,
    );
    assert!(report.complete(), "{report:?}");
    assert_eq!(report.undo.removed_links.len(), 1, "{report:?}");
}

#[test]
fn a_lost_edge_page_is_sent_again_and_counts_each_link_once() {
    for fault in [Fault::LoseAfter, Fault::LoseBefore] {
        let mut server = Server::new();
        companies(&mut server, &["Acme"]);
        // The list, the titles, the item page, then the edge page.
        server.faults.insert(4, fault);
        let report = import(&mut server, TWO, titled(false), 0);
        assert!(report.complete(), "{report:?}");
        assert_eq!(report.undo.added_links.len(), 2, "{report:?}");
        assert_eq!(server.edges.len(), 2);
    }
}

#[test]
fn a_refused_link_is_reported_and_the_record_stays_saved() {
    let mut server = Server::new();
    companies(&mut server, &["Acme"]);
    server.faults.insert(
        4,
        Fault::Meddle(|server| {
            server.items.retain(|_, item| item.type_id != "company");
        }),
    );
    let report = import(
        &mut server,
        "id,Title,Company\n1,Ada,Acme\n",
        titled(false),
        0,
    );
    assert_eq!(report.created, 1, "{report:?}");
    assert_eq!(report.links_not_written.len(), 1, "{report:?}");
    assert!(!report.complete());
    assert_eq!(total(&report), 1);
}

#[test]
fn a_link_changed_after_the_preview_is_left_as_it_is() {
    for clear in [true, false] {
        let mut server = Server::new();
        companies(&mut server, &["Acme", "Globex", "Initech"]);
        import(
            &mut server,
            "id,Title,Company\n1,Ada,Acme\n",
            titled(true),
            0,
        );
        let text = if clear {
            "id,Title,Company\n1,Ada,\n"
        } else {
            "id,Title,Company\n1,Ada,Globex\n"
        };
        let mut options = titled(true);
        options.clear = clear;
        let mut machine = Machine::with_ids(
            plan(text, contacts(), options).unwrap(),
            false,
            Box::new(Counter(100)),
        );
        drive(&mut machine, &mut server);
        // Someone moves the link while the preview waits for a yes.
        for edge in server.edges.values_mut() {
            edge.to = "01900000-0000-7000-8000-0000000c0002".into();
            edge.version += 1;
        }
        let mut step = machine.confirm();
        let report = loop {
            match step {
                crate::Step::Done(report) => break *report,
                crate::Step::Send(request) => step = machine.feed(server.handle(&request)),
            }
        };
        assert_eq!(report.changed_since_preview.len(), 1, "{report:?}");
        assert_eq!(server.edges.len(), 1);
        assert_eq!(total(&report), 1);
    }
}

#[test]
fn a_lost_move_is_sent_again_under_its_key() {
    let mut server = Server::new();
    companies(&mut server, &["Acme", "Globex"]);
    import(
        &mut server,
        "id,Title,Company\n1,Ada,Acme\n",
        titled(true),
        0,
    );
    let before = server.requests.len();
    // The list, the titles, then the move.
    server.faults.insert(before + 3, Fault::LoseAfter);
    let report = import(
        &mut server,
        "id,Title,Company\n1,Ada,Globex\n",
        titled(true),
        100,
    );
    assert!(report.complete(), "{report:?}");
    assert_eq!(report.undo.moved_links.len(), 1);
    let moves: Vec<_> = server
        .requests
        .iter()
        .filter(|request| request.method == Method::Patch)
        .collect();
    assert_eq!(moves.len(), 2);
    assert_eq!(moves[0].idempotency_key, moves[1].idempotency_key);
}

#[test]
fn two_columns_of_one_edge_type_are_refused() {
    let mut options = titled(false);
    let mut second = company(LinkBy::Title, false);
    second.header = "Title".into();
    options.links.push(second);
    let refused = plan("id,Title,Company\n1,Ada,Acme\n", contacts(), options).unwrap_err();
    assert!(
        refused.to_string().contains("an edge type of its own"),
        "{refused}"
    );
}

#[test]
fn an_item_that_takes_one_edge_from_others_refuses_two_records_naming_it() {
    let mut server = Server::new();
    companies(&mut server, &["Acme"]);
    let mut link = company(LinkBy::Title, false);
    link.one_to = true;
    let preview = preview(plan(TWO, contacts(), linking(link)).unwrap(), &mut server);
    assert_eq!(preview.counts.refused, 2, "{preview:?}");
    assert!(preview.records[0].links.is_empty());
}

#[test]
fn the_preview_says_what_would_happen_to_each_link() {
    let mut server = Server::new();
    let ids = companies(&mut server, &["Acme"]);
    let preview = preview(
        plan("id,Title,Company\n1,Ada,Acme\n", contacts(), titled(false)).unwrap(),
        &mut server,
    );
    assert_eq!(preview.link_counts.added, 1);
    assert_eq!(
        preview.records[0].links[0].action,
        LinkAction::Add {
            to: ids[0].as_str().into()
        }
    );
    assert!(server.posts().is_empty());
}

#[test]
fn a_link_whose_item_went_to_the_bin_after_the_preview_is_not_counted_removed() {
    let mut server = Server::new();
    companies(&mut server, &["Acme"]);
    import(
        &mut server,
        "id,Title,Company\n1,Ada,Acme\n",
        titled(false),
        0,
    );
    let mut options = titled(false);
    options.clear = true;
    let mut machine = Machine::with_ids(
        plan("id,Title,Company\n1,Ada,\n", contacts(), options).unwrap(),
        false,
        Box::new(Counter(100)),
    );
    drive(&mut machine, &mut server);
    let ada = contact(&server, "1");
    server.items.get_mut(&ada).unwrap().state = "trashed".into();
    let mut step = machine.confirm();
    let report = loop {
        match step {
            crate::Step::Done(report) => break *report,
            crate::Step::Send(request) => step = machine.feed(server.handle(&request)),
        }
    };
    assert_eq!(report.changed_since_preview.len(), 1, "{report:?}");
    assert_eq!(server.edges.len(), 1);
    assert_eq!(total(&report), 1);
}

#[test]
fn links_are_sent_in_pages_under_the_body_limit() {
    let mut server = Server::new();
    companies(&mut server, &["Acme"]);
    let text: String = std::iter::once("id,Title,Company\n".to_string())
        .chain((0..5000).map(|n| format!("{n},Person {n},Acme\n")))
        .collect();
    // The stand-in refuses a page over the server's 1 MiB.
    let report = import(&mut server, &text, titled(false), 0);
    assert!(report.complete(), "{:?}", report.stopped);
    assert_eq!(
        (report.undo.added_links.len(), server.edges.len()),
        (5000, 5000)
    );
    let pages = server.requests.iter().filter(|r| r.path == "/edges/bulk");
    assert!(pages.count() > 1);
}

#[test]
fn a_link_edited_while_removals_run_is_not_removed() {
    let mut server = Server::new();
    companies(&mut server, &["Acme"]);
    import(
        &mut server,
        "id,Title,Company\n1,Ada,Acme\n2,Grace,Acme\n",
        titled(false),
        0,
    );
    let mut options = titled(false);
    options.clear = true;
    let mut machine = Machine::with_ids(
        plan("id,Title,Company\n1,Ada,\n2,Grace,\n", contacts(), options).unwrap(),
        false,
        Box::new(Counter(100)),
    );
    drive(&mut machine, &mut server);
    let mut step = machine.confirm();
    let mut edited = None;
    let report = loop {
        match step {
            crate::Step::Done(report) => break *report,
            crate::Step::Send(request) => {
                if request.method == Method::Delete && edited.is_none() {
                    // Someone edits the link after the import last read it.
                    let id = request.path.trim_start_matches("/edges/").to_string();
                    server.edges.get_mut(&id).unwrap().version += 1;
                    edited = Some(id);
                }
                step = machine.feed(server.handle(&request));
            }
        }
    };
    let edited = edited.unwrap();
    assert_eq!(
        server.edges.keys().collect::<Vec<_>>(),
        [&edited],
        "{report:?}"
    );
    assert_eq!(report.undo.removed_links.len(), 1, "{report:?}");
    assert_eq!(
        (report.updated, report.changed_since_preview.len()),
        (1, 1),
        "{report:?}"
    );
}

#[test]
fn a_name_an_edge_type_goes_by_from_its_other_end_is_refused_in_the_apis_terms() {
    let registry = Registry::new(
        &[json!({ "id": "contact" })],
        vec![json!({ "id": WORKS_AT, "reverse_name": "employs" })],
    );
    let specs = link_specs(&["Company=employs:company".into()]).unwrap();
    let refused = resolve_links(&specs, "contact", &registry, &mut |_| Ok(Map::new())).unwrap_err();
    assert!(
        refused.contains("\"employs\" is the name the edge type works-at goes by")
            && refused.contains("POST /edges/bulk")
            && !refused.contains("marfa"),
        "{refused}"
    );
}

#[test]
fn a_name_too_long_to_look_up_refuses_its_record_alone() {
    let field = LinkBy::Field {
        name: "domain".into(),
        definition: json!({ "type": "string" }),
    };
    let source = LinkBy::Source {
        source: "import:company/list".into(),
    };
    for (by, found, length, why) in [
        (
            field,
            "acme.example",
            3_000,
            "cannot be written in a filter",
        ),
        (source, "K0", 1_000_000, "is too long to look an item up by"),
    ] {
        let mut server = Server::new();
        companies(&mut server, &["Acme"]);
        let long = "x".repeat(length);
        let text = format!("id,Title,Company\n1,Ada,{found}\n2,Grace,{long}\n");
        let import = plan(&text, contacts(), linking(company(by, false))).unwrap();
        let preview = preview(import, &mut server);
        assert_eq!((preview.counts.new, preview.counts.refused), (1, 1));
        assert!(refusals(&preview)[0].contains(why), "{preview:?}");
    }
}

#[test]
fn a_link_reaches_an_item_too_large_to_read_by_a_field_a_title_or_a_source_id() {
    let field = LinkBy::Field {
        name: "domain".into(),
        definition: json!({ "type": "string" }),
    };
    let source = LinkBy::Source {
        source: "import:company/list".into(),
    };
    for (by, names) in [
        (field, ["acme.example", "globex.example", "initech.example"]),
        (LinkBy::Title, ["Acme", "Globex", "Initech"]),
        (source, ["K0", "K1", "K2"]),
    ] {
        let mut server = Server::new();
        let ids = companies(&mut server, &["Acme", "Globex", "Initech"]);
        server.most_values = Some(60);
        let large = server.items.get_mut(&ids[1]).unwrap();
        large.properties.insert("track".into(), json!(vec![0; 100]));
        let text = format!(
            "id,Title,Company\n1,Ada,{}\n2,Grace,{}\n3,Mary,{}\n4,Jean,{}\n",
            names[0], names[1], names[2], names[1]
        );
        let options = linking(company(by.clone(), false));
        let report = import(&mut server, &text, options, 0);
        assert!(report.complete(), "{by:?}: {report:?}");
        for (key, company) in [("1", 0), ("2", 1), ("3", 2), ("4", 1)] {
            let from = contact(&server, key);
            assert!(
                server
                    .links()
                    .contains(&(&from, WORKS_AT, ids[company].as_str())),
                "{by:?}: {key}"
            );
        }
        assert_eq!(server.links().len(), 4, "{by:?}");
    }
}

#[test]
fn an_item_too_large_to_read_is_linked_only_where_its_field_holds_the_text() {
    let by = LinkBy::Field {
        name: "domain".into(),
        definition: json!({ "type": "string" }),
    };
    let mut server = Server::new();
    let ids = companies(&mut server, &["Acme"]);
    server.most_values = Some(60);
    let large = server.items.get_mut(&ids[0]).unwrap();
    large
        .properties
        .insert("domain".into(), json!("2026-05-05T00:00:00Z"));
    large.properties.insert("track".into(), json!(vec![0; 100]));
    let text = "id,Title,Company\n1,Ada,2026-05-05T01:00:00+01:00\n";
    let report = import(&mut server, text, linking(company(by, false)), 0);
    assert_eq!(report.refused.len(), 1, "{report:?}");
    assert_eq!(server.links().len(), 0);
}

#[test]
fn an_items_edges_are_counted_alike_however_many_pages_they_come_in() {
    let held = |page: usize| {
        let mut server = Server::new();
        companies(&mut server, &["Acme", "Globex"]);
        import(&mut server, TWO, titled(false), 0);
        let ada = contact(&server, "1");
        for at in 0..4 {
            server.link(&format!("more-{at}"), WORKS_AT, &ada, "elsewhere", None);
        }
        server.page = page;
        server.requests.clear();
        let plan = plan(TWO, contacts(), titled(false)).unwrap();
        let mut machine = Machine::with_ids(plan, false, Box::new(Counter(100)));
        drive(&mut machine, &mut server);
        let followed = server
            .requests
            .iter()
            .any(|request| request.path.ends_with("/edges"));
        assert_eq!(followed, page < 5);
        machine.held()
    };
    assert_eq!(held(1), held(10));
}

#[test]
fn an_item_with_more_edges_than_can_be_read_refuses_its_own_record() {
    let mut server = Server::new();
    companies(&mut server, &["Acme", "Globex"]);
    import(&mut server, TWO, titled(false), 0);
    let ada = contact(&server, "1");
    for at in 0..4 {
        server.link(&format!("more-{at}"), WORKS_AT, &ada, "elsewhere", None);
    }
    let text = "id,Title,Company\n1,Ada,Globex\n2,Grace,Globex\n";
    // The first answer has a page of the item's edges, and the next is of the rest.
    let next = server.requests.len() + 2;
    server.faults.insert(next, Fault::TooLarge);
    let report = import(&mut server, text, titled(false), 100);
    assert_eq!(
        server.requests[next - 1].path,
        format!("/items/{ada}/edges")
    );
    assert_eq!((report.updated, report.refused.len()), (1, 1), "{report:?}");
    let reason = report.refused[0].reasons[0].to_string();
    assert!(
        reason.contains("under the key \"1\" is too large to compare"),
        "{reason}"
    );
}

#[test]
fn a_listed_failure_gives_its_reason_however_many_failed_before_it() {
    const FAILED: usize = 2 * LISTED + 1;
    let mut server = Server::new();
    let ids = companies(&mut server, &["Acme", "Globex"]);
    let records = |first: &str| {
        let rest: String = (1..=FAILED).map(|at| format!("{at},A,Acme\n")).collect();
        format!("id,Title,Company\n0,A,{first}\n{rest}")
    };
    // Its first record has a link to take away, which is done after every other record's link has failed.
    import(
        &mut server,
        "id,Title,Company\n0,A,Acme\n",
        titled(false),
        0,
    );
    let clearing = || Options {
        clear: true,
        ..titled(false)
    };
    let mut machine = Machine::with_ids(
        plan(&records(""), contacts(), clearing()).unwrap(),
        true,
        Box::new(Counter(100)),
    );
    let mut step = machine.start();
    let report = loop {
        match step {
            Step::Done(report) => break *report,
            Step::Send(request) => {
                if request.path == "/edges/bulk" {
                    server.items.remove(&ids[0]);
                }
                let removal = request.method == Method::Delete;
                step = machine.feed(if removal {
                    refusal("The removal was refused.")
                } else {
                    server.handle(&request)
                });
            }
        }
    };
    assert_eq!(
        (report.failed.len(), report.links_not_written.len()),
        (1, FAILED)
    );
    assert_eq!(
        &*report.failed[0].note,
        "link works-at: The removal was refused."
    );
    assert!(
        report.links_not_written[LISTED - 1]
            .note
            .contains("item_not_found")
    );
}

fn refusal(message: &str) -> Answer {
    Answer::reply(
        400,
        json!({ "error": { "code": "validation_error", "message": message } }),
    )
}
