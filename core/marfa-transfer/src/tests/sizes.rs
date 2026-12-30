use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::server::{Fault, Item, Server, Sizes, body_bytes};
use super::*;
use crate::link::LinkBy;
use crate::run::MAX_ITEM_PAGE;
use crate::{Link, Report, Request, Step};

const WORDS: usize = 1000;

fn notes() -> Target {
    let Value::Object(fields) =
        json!({ "title": { "type": "string" }, "body": { "type": "string" } })
    else {
        unreachable!()
    };
    Target::Items {
        type_id: "note".into(),
        fields,
    }
}

fn keyed() -> Options {
    Options {
        name: "file".into(),
        key: Some("Ref".into()),
        ..Options::default()
    }
}

fn file(records: usize, words: impl Fn(usize) -> usize) -> String {
    std::iter::once("Ref,Title,Body\n".to_string())
        .chain((0..records).map(|at| format!("K{at},N {at},{}\n", "w".repeat(words(at)))))
        .collect()
}

fn notes_of(records: usize, server: &mut Server) -> Report {
    let text = file(records, |_| WORDS);
    run(plan(&text, notes(), keyed()).unwrap(), server, 0)
}

fn sized(sizes: Sizes) -> Server {
    let mut server = Server::new();
    server.sizes = Some(sizes);
    server
}

fn to<'a>(server: &'a Server, path: &str) -> Vec<&'a Request> {
    let sent = server.requests.iter();
    sent.filter(|request| request.path == path).collect()
}

fn failures(report: &Report) -> Vec<(Option<&str>, &str)> {
    let failed = report.failed.iter();
    failed
        .map(|mark| (mark.key.as_deref(), &*mark.note))
        .collect()
}

#[test]
fn items_are_all_written_in_requests_that_fit_the_limit_a_refusal_names() {
    let mut server = sized(Sizes::of(100_000, usize::MAX));
    let report = notes_of(600, &mut server);
    assert!(report.complete(), "{report:?}");
    assert_eq!((report.created, server.items.len()), (600, 600));
    let pages = to(&server, "/items/bulk");
    let over = |page: &&Request| body_bytes(page) > 100_000;
    assert_eq!(pages.iter().filter(|page| over(page)).count(), 1);
    let bytes: usize = pages[1..].iter().map(|page| body_bytes(page)).sum();
    assert_eq!(
        pages.len() - 1,
        bytes.div_ceil(100_000),
        "the pages are full"
    );
}

#[test]
fn rows_are_all_written_in_requests_that_fit() {
    let text: String = std::iter::once("Name,Note\n".to_string())
        .chain((0..500).map(|at| format!("Wine {at},{}\n", "w".repeat(WORDS))))
        .collect();
    let mut server = sized(Sizes::of(usize::MAX, 50_000));
    let import = plan(&text, cellar(), Options::default()).unwrap();
    let report = run(import, &mut server, 0);
    assert!(report.complete(), "{report:?}");
    assert_eq!(report.created, 500);
    assert_eq!(server.rows[&rows_key()].len(), 500);
}

#[test]
fn a_record_that_fills_a_request_is_written_and_one_byte_more_refuses_it_alone() {
    let text = file(3, |at| if at == 1 { 3 * WORDS } else { WORDS });
    let import = || plan(&text, notes(), keyed()).unwrap();
    let mut server = sized(Sizes::of(3_500, usize::MAX));
    assert!(run(import(), &mut server, 0).complete());
    let whole = to(&server, "/items/bulk")
        .into_iter()
        .map(body_bytes)
        .filter(|bytes| *bytes <= 3_500)
        .max()
        .unwrap();

    let mut server = sized(Sizes::of(whole, usize::MAX));
    let report = run(import(), &mut server, 0);
    assert!(report.complete(), "{report:?}");

    let mut server = sized(Sizes::of(whole - 1, usize::MAX));
    let report = run(import(), &mut server, 0);
    assert_eq!((report.created, report.stopped.as_deref()), (2, None));
    let [(Some("K1"), why)] = failures(&report)[..] else {
        panic!("{report:?}");
    };
    assert!(why.contains(&format!("{} bytes", whole - 1)), "{why}");
    assert!(why.contains("`max_bulk_request_bytes`"), "{why}");
    assert!(why.ends_with("then import the file again."), "{why}");
}

#[test]
fn a_record_too_large_says_to_import_again_only_where_that_finds_what_is_there() {
    let text = format!("Name,Note\nA,short\nB,{}\n", "w".repeat(3 * WORDS));
    let made = || Target::NewTable {
        title: "Cellar".into(),
    };
    for (target, options, again) in [
        (cellar(), super::keyed("Name"), true),
        (cellar(), Options::default(), false),
        (made(), super::keyed("Name"), false),
        (made(), Options::default(), false),
    ] {
        let mut server = sized(Sizes::of(usize::MAX, 2_000));
        let report = run(plan(&text, target, options).unwrap(), &mut server, 0);
        assert_eq!((report.created, report.failed.len()), (1, 1), "{report:?}");
        let why = failures(&report)[0].1;
        assert!(why.contains("2000 bytes") && why.contains("`max_request_bytes`"));
        assert_eq!(why.contains("again"), again, "{why}");
    }
}

#[test]
fn a_limit_lowered_while_an_import_runs_fails_no_record_that_fits() {
    let mut server = sized(Sizes::of(100_000, usize::MAX));
    for (request, lower) in [
        (
            5,
            (|server| server.sizes = Some(Sizes::of(20_000, usize::MAX))) as fn(&mut Server),
        ),
        (9, |server| {
            server.sizes = Some(Sizes::of(1_500, usize::MAX))
        }),
    ] {
        server.faults.insert(request, Fault::Meddle(lower));
    }
    let report = notes_of(600, &mut server);
    assert!(report.complete(), "{report:?}");
    assert_eq!((report.created, server.items.len()), (600, 600));
}

#[test]
fn a_record_is_held_to_the_lowest_limit_met_though_the_limit_is_raised_again() {
    let text = file(60, |at| if at == 59 { 6 * WORDS } else { WORDS });
    let mut server = sized(Sizes::of(100_000, usize::MAX));
    let sizes: [fn(&mut Server); 2] = [
        |server| server.sizes = Some(Sizes::of(5_000, usize::MAX)),
        |server| server.sizes = None,
    ];
    for (request, set) in [2, 6].into_iter().zip(sizes) {
        server.faults.insert(request, Fault::Meddle(set));
    }
    let report = run(plan(&text, notes(), keyed()).unwrap(), &mut server, 0);
    assert_eq!(report.created, 59);
    let [(Some("K59"), why)] = failures(&report)[..] else {
        panic!("{report:?}");
    };
    assert!(why.contains("5000 bytes"), "{why}");
}

#[test]
fn a_server_that_refuses_every_size_and_names_no_limit_ends_the_import() {
    let mut server = sized(Sizes {
        said: false,
        ..Sizes::of(1, 1)
    });
    let report = notes_of(100, &mut server);
    assert_eq!((report.created, report.failed.len()), (0, 100));
    let pages = to(&server, "/items/bulk").len();
    assert!(pages < 120, "{pages} requests for 100 records");
    let why = failures(&report)[0].1;
    assert!(why.contains("too large"), "{why}");

    let mut server = sized(Sizes {
        said: false,
        ..Sizes::of(30_000, 1)
    });
    let report = notes_of(MAX_ITEM_PAGE / 10, &mut server);
    assert!(report.complete(), "{report:?}");
}

#[test]
fn a_limit_no_record_fits_is_asked_about_once_for_them_all() {
    let mut server = sized(Sizes::of(1, usize::MAX));
    let report = notes_of(100, &mut server);
    assert_eq!((report.created, report.failed.len()), (0, 100));
    assert_eq!(to(&server, "/items/bulk").len(), 1);
}

#[test]
fn a_page_whose_earlier_send_may_be_saved_is_never_cut() {
    let mut server = Server::new();
    server.faults.insert(2, Fault::LoseAfter);
    let lower: fn(&mut Server) = |server| server.sizes = Some(Sizes::of(10_000, usize::MAX));
    server.faults.insert(3, Fault::Meddle(lower));
    let report = notes_of(20, &mut server);
    assert_eq!(to(&server, "/items/bulk").len(), 2);
    assert_eq!((report.unsettled.len(), report.failed.len()), (20, 0));
    assert_eq!(server.items.len(), 20);
}

fn company() -> Options {
    let types: BTreeSet<String> = ["company".to_string()].into();
    let link = Link {
        header: "Company".into(),
        edge_type: "works-at".into(),
        type_id: "company".into(),
        by: LinkBy::Title,
        within: types.clone(),
        admitted: types,
        one_from: false,
        one_to: false,
    };
    Options {
        links: vec![link],
        ..keyed()
    }
}

fn linked(server: &mut Server, by: LinkBy, records: usize) -> Report {
    run(linking(server, by, records), server, 0)
}

fn linking(server: &mut Server, by: LinkBy, records: usize) -> Import {
    for at in 0..records {
        let id = format!("01900000-0000-7000-8000-0000000c{at:04x}");
        let title = json!({ "title": format!("Company {at}") });
        let (source, key) = (Some("import:company/list"), format!("C{at}"));
        let properties = title.as_object().unwrap().clone();
        let item = Item::new(
            &id,
            "company",
            source,
            Some(&key),
            properties,
            Vec::new(),
            1,
        );
        server.items.insert(id, item);
    }
    let name = match by {
        LinkBy::Source { .. } => "C",
        _ => "Company ",
    };
    let text: String = std::iter::once("Ref,Title,Company\n".to_string())
        .chain((0..records).map(|at| format!("K{at},N {at},{name}{at}\n")))
        .collect();
    let mut options = company();
    options.links[0].by = by;
    plan(&text, notes(), options).unwrap()
}

#[test]
fn every_link_is_looked_up_and_written_in_requests_that_fit() {
    let source = || LinkBy::Source {
        source: "import:company/list".into(),
    };
    for (by, path) in [
        (LinkBy::Title, "/items/titles"),
        (source(), "/items/lookup"),
    ] {
        let mut server = sized(Sizes::of(usize::MAX, 1_000));
        let report = linked(&mut server, by, 300);
        assert!(report.complete(), "{report:?}");
        assert_eq!((report.created, server.edges.len()), (300, 300));
        for path in [path, "/edges/bulk"] {
            let sent = to(&server, path);
            let over = sent.iter().filter(|sent| body_bytes(sent) > 1_000).count();
            assert_eq!(over, usize::from(path != "/edges/bulk"), "{path}");
        }
    }
}

#[test]
fn a_limit_raised_after_the_preview_no_longer_holds_at_the_confirm() {
    let mut server = sized(Sizes::of(usize::MAX, 200));
    let import = linking(&mut server, LinkBy::Title, 30);
    let mut machine = Machine::with_ids(import, false, Box::new(Counter(0)));
    drive(&mut machine, &mut server);
    let lookups = to(&server, "/items/titles");
    assert!(
        lookups.iter().any(|sent| body_bytes(sent) > 200),
        "the witness"
    );
    server.sizes = None;
    let mut step = machine.confirm();
    let report = loop {
        match step {
            Step::Send(request) => step = machine.feed(server.handle(&request)),
            Step::Done(report) => break report,
        }
    };
    assert!(report.complete(), "{report:?}");
    assert_eq!(server.edges.len(), 30);
}

#[test]
fn a_second_run_reads_the_items_it_changed_in_requests_that_fit() {
    let mut server = Server::new();
    assert!(notes_of(50, &mut server).complete());
    server.sizes = Some(Sizes::of(usize::MAX, 500));
    let text = file(50, |_| WORDS + 1);
    let report = run(plan(&text, notes(), keyed()).unwrap(), &mut server, 1000);
    assert!(report.complete(), "{report:?}");
    let changed = &report.undo.changed_items;
    assert_eq!(changed.len(), 50);
    assert!(changed.iter().all(|item| item.after == Some(2)));
}

#[test]
fn a_link_that_does_not_fit_leaves_its_saved_record_reported_as_missing_it() {
    let mut server = sized(Sizes::of(usize::MAX, 200));
    let report = linked(&mut server, LinkBy::Title, 3);
    assert_eq!((report.created, server.edges.len()), (3, 0));
    assert_eq!(report.stopped, None);
    assert_eq!(report.links_not_written.len(), 3);
    assert!(!report.complete());
    let note = &report.links_not_written[0].note;
    assert!(
        note.contains("200 bytes") && note.contains("`max_request_bytes`"),
        "{note}"
    );
}

#[test]
fn a_name_too_long_for_a_request_refuses_its_record_alone() {
    let mut server = sized(Sizes::of(usize::MAX, 400));
    let text = format!("Ref,Title,Company\n1,A,{}\n2,B,\n", "c".repeat(500));
    let import = plan(&text, notes(), company()).unwrap();
    let report = run(import, &mut server, 0);
    assert_eq!((report.created, report.refused.len()), (1, 1));
    let why = report.refused[0].reasons[0].to_string();
    assert!(
        why.contains("400 bytes") && why.contains("`max_request_bytes`"),
        "{why}"
    );
}
