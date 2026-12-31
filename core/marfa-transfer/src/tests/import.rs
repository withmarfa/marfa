use serde_json::json;

use super::workbook::{X, workbook};
use super::*;
use crate::import::{Key, LISTED, Outcome};
use crate::read::MAX_RECORD_VALUES;
use crate::run::MAX_ITEM_PAGE_BYTES;
use crate::sheet::Position;
use crate::{Formats, MAX_KEPT_BYTES};

fn new_table(text: &str, options: Options) -> Result<Import, Refusal> {
    plan(
        text,
        Target::NewTable {
            title: "Cellar".into(),
        },
        Options {
            name: "cellar".into(),
            ..options
        },
    )
}

fn kinds(import: &Import) -> Vec<(String, String)> {
    import
        .new_columns()
        .unwrap()
        .iter()
        .map(|(name, definition)| (name.clone(), definition["type"].as_str().unwrap().into()))
        .collect()
}

fn pair(name: &str, kind: &str) -> (String, String) {
    (name.into(), kind.into())
}

#[test]
fn a_new_table_takes_names_from_headers_and_kinds_only_where_every_value_fits() {
    let import = new_table(
        "Wine Name,Vintage,Price,Bottled,Code,Opened,Mixed\n\
         Rioja,2019,12.5,true,007,2024-05-01,3\n\
         Fino,2020,8,false,010,2024-06-02,n/a\n\
         Cava,,,,,,\n",
        Options::default(),
    )
    .unwrap();
    assert_eq!(
        kinds(&import),
        [
            pair("wine_name", "string"),
            pair("vintage", "integer"),
            pair("price", "number"),
            pair("bottled", "boolean"),
            pair("code", "string"),
            pair("opened", "date"),
            pair("mixed", "string"),
        ]
    );
    assert_eq!(
        import.new_columns().unwrap()["wine_name"]["label"],
        json!("Wine Name")
    );

    let forced = new_table(
        "Vintage\n2019\n",
        Options {
            kinds: [("vintage".to_string(), "string".to_string())].into(),
            ..Options::default()
        },
    )
    .unwrap();
    assert_eq!(kinds(&forced), [pair("vintage", "string")]);
    let by_header = new_table(
        "Wine Name,Vintage\nRioja,2019\n",
        Options {
            kinds: [("Wine Name".to_string(), "string".to_string())].into(),
            ..Options::default()
        },
    )
    .unwrap();
    assert_eq!(
        kinds(&by_header),
        [pair("wine_name", "string"), pair("vintage", "integer")]
    );
    let bad = new_table(
        "Vintage\n2019\n",
        Options {
            kinds: [("vintage".to_string(), "thumbnail".to_string())].into(),
            ..Options::default()
        },
    );
    assert!(matches!(bad, Err(Refusal::Choice(_))));
}

#[test]
fn headers_that_fit_one_name_are_told_apart() {
    let import = new_table("Wine Name,wine-name\na,b\n", Options::default()).unwrap();
    let names: Vec<String> = import.new_columns().unwrap().keys().cloned().collect();
    assert_eq!(names, ["wine_name", "wine_name_2"]);
}

#[test]
fn headers_match_names_then_labels_and_unmatched_ones_refuse_the_file() {
    let import = plan(
        "Name,VINTAGE,Price ($)\nRioja,2019,9\n",
        cellar(),
        Options::default(),
    )
    .unwrap();
    assert_eq!(
        import.routing(),
        [
            ("Name", Some("name")),
            ("VINTAGE", Some("vintage")),
            ("Price ($)", Some("price"))
        ]
    );

    let refused = plan("Name,Region\nRioja,Spain\n", cellar(), Options::default()).unwrap_err();
    assert!(refused.to_string().contains("\"Region\""), "{refused}");

    let skipped = Options {
        skip: vec!["Region".into()],
        ..Options::default()
    };
    let import = plan("Name,Region\nRioja,Spain\n", cellar(), skipped).unwrap();
    assert_eq!(import.routing()[1], ("Region", None));

    let mapped = Options {
        map: [("Region".to_string(), "note".to_string())].into(),
        ..Options::default()
    };
    let import = plan("Name,Region\nRioja,Spain\n", cellar(), mapped).unwrap();
    assert_eq!(import.records[0].values["note"], json!("Spain"));

    let twice = plan("Name,name\nRioja,x\n", cellar(), Options::default());
    assert!(matches!(twice, Err(Refusal::Choice(_))));
}

#[test]
fn a_cell_that_does_not_fit_is_refused_with_its_row_column_and_reason() {
    let long = "x".repeat(25);
    let text = format!(
        "Name,Vintage,Opened,Price\n\
         {long},2019,2024-05-01,1\n\
         Rioja,9007199254740993,2024-05-01,1\n\
         Fino,007,2024-05-01,1\n\
         Cava,2020,03/04/2026,1\n\
         Sherry,2020,2024-05-01,cheap\n\
         ,2020,2024-05-01,1\n\
         Port,2020,2024-05-01,1\n"
    );
    let preview = preview(
        plan(&text, cellar(), Options::default()).unwrap(),
        &mut Server::new(),
    );
    let refusals: Vec<(Position, Option<&str>, Option<&str>)> = preview
        .records
        .iter()
        .filter_map(|record| match &record.outcome {
            Outcome::Refused(reasons) => {
                assert!(!reasons[0].message.is_empty());
                Some((
                    record.position,
                    reasons[0].header.as_deref(),
                    reasons[0].column.as_deref(),
                ))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        refusals,
        [
            (Position::Line(2), Some("Name"), Some("name")),
            (Position::Line(3), Some("Vintage"), Some("vintage")),
            (Position::Line(4), Some("Vintage"), Some("vintage")),
            (Position::Line(5), Some("Opened"), Some("opened")),
            (Position::Line(6), Some("Price"), Some("price")),
            (Position::Line(7), Some("Name"), Some("name")),
        ]
    );
    assert_eq!(preview.counts.new, 1);
}

#[test]
fn an_ambiguous_date_needs_a_format_and_then_follows_it() {
    let text = "Name,Opened\nRioja,03/04/2026\n";
    for (format, expected) in [("DD/MM/YYYY", "2026-04-03"), ("MM/DD/YYYY", "2026-03-04")] {
        let options = Options {
            formats: Formats {
                column_date_formats: [("Opened".to_string(), format.to_string())].into(),
                ..Formats::default()
            },
            ..Options::default()
        };
        let import = plan(text, cellar(), options).unwrap();
        assert_eq!(import.records[0].values["opened"], json!(expected));
    }
    assert!(
        !plan(text, cellar(), Options::default()).unwrap().records[0]
            .reasons
            .is_empty()
    );
}

#[test]
fn a_column_date_format_is_read_for_its_column_alone() {
    let text = "Name,Opened,Note\nRioja,03/04/2026,03/04/2026\n";
    let options = |header: &str| Options {
        formats: Formats {
            column_date_formats: [(header.to_string(), "DD/MM/YYYY".to_string())].into(),
            ..Formats::default()
        },
        ..Options::default()
    };
    let import = plan(text, cellar(), options("opened")).unwrap();
    assert_eq!(import.records[0].values["opened"], json!("2026-04-03"));
    assert_eq!(import.records[0].values["note"], json!("03/04/2026"));
    assert!(import.records[0].reasons.is_empty());

    let refused = plan(text, cellar(), options("missing")).unwrap_err();
    assert!(refused.to_string().contains("\"missing\""), "{refused}");
}

#[test]
fn a_row_over_the_size_a_row_holds_is_refused() {
    let text = format!(
        "Name,Note\nRioja,{}\nFino,{}\n",
        "x".repeat(70_000),
        "x".repeat(60_000)
    );
    let preview = preview(
        plan(&text, cellar(), Options::default()).unwrap(),
        &mut Server::new(),
    );
    assert!(matches!(preview.records[0].outcome, Outcome::Refused(_)));
    assert_eq!(preview.records[1].outcome, Outcome::New);
}

#[test]
fn workbook_dates_follow_the_workbook_in_either_system() {
    for (date1904, expected) in [(false, "2023-03-15"), (true, "2027-03-16")] {
        let bytes = workbook(
            &[(
                "Cellar",
                vec![
                    vec![X::T("Name"), X::T("Opened")],
                    vec![X::T("Rioja"), X::D(45000.0)],
                ],
            )],
            date1904,
        );
        let sheet = read(&bytes, Format::Xlsx, &ReadOptions::default()).unwrap();
        let import = Import::new(sheet, cellar(), Options::default()).unwrap();
        assert_eq!(import.records[0].values["opened"], json!(expected));
    }
}

#[test]
fn blank_repeated_and_doubled_keys_are_refused() {
    let mut server = Server::new();
    server.rows.insert(
        rows_key(),
        vec![
            server::Row {
                id: "01900000-0000-7000-8000-000000000001".into(),
                values: json!({"name": "Cava"}).as_object().unwrap().clone(),
            },
            server::Row {
                id: "01900000-0000-7000-8000-000000000002".into(),
                values: json!({"name": "Cava"}).as_object().unwrap().clone(),
            },
        ],
    );
    let text = "Name,Vintage\nRioja,2019\nRioja,2020\nCava,2018\nFino,2021\n";
    let preview = preview(plan(text, cellar(), keyed("name")).unwrap(), &mut server);
    let outcomes: Vec<&Outcome> = preview
        .records
        .iter()
        .map(|record| &record.outcome)
        .collect();
    let Outcome::Refused(first) = outcomes[0] else {
        panic!("{outcomes:?}")
    };
    assert!(first[0].message.contains("line 2") && first[0].message.contains("line 3"));
    assert!(matches!(outcomes[1], Outcome::Refused(_)));
    let Outcome::Refused(doubled) = outcomes[2] else {
        panic!("{outcomes:?}")
    };
    assert!(
        doubled[0].message.contains("matches 2"),
        "{}",
        doubled[0].message
    );
    assert_eq!(outcomes[3], &Outcome::New);

    let blank = plan("Name,Vintage\n,2019\n", cellar(), keyed("name")).unwrap();
    assert!(blank.records[0].reasons[0].message.contains("blank"));
}

#[test]
fn a_refused_record_keeps_its_key_whatever_refuses_it() {
    const ID: &str = "01900000-0000-7000-8000-000000000001";
    // The first record of each file is refused for itself, and the second names the same row or item.
    let too_many = format!("[{}0]", "0,".repeat(MAX_RECORD_VALUES));
    let quoted = |list: &str| format!("\"{}\"", list.replace('"', "\"\""));
    let long = "n".repeat(70_000);
    let huge = "n".repeat(MAX_ITEM_PAGE_BYTES + 1);
    let columns = json!({
        "name": { "type": "string" }, "opened": { "type": "datetime" }, "note": { "type": "string" },
        "price": { "type": "number" }, "list": { "type": "array" }, "sizes": { "type": "array" },
    });
    let columns = columns.as_object().unwrap();
    let rows = || Target::Rows {
        item: CELLAR.into(),
        table: "wines".into(),
        columns: columns.clone(),
    };
    let items = || Target::Items {
        type_id: "wine".into(),
        fields: columns.clone(),
    };
    let csv_of = |header: &str, first: &str, second: &str| {
        format!("{header}\n{first}\n{second}\n").into_bytes()
    };
    type Case = (String, Format, Vec<u8>, Target, Options);
    let mut cases: Vec<Case> = Vec::new();
    for (key, header, of) in [
        ("a column", "Name", "Cava"),
        ("a time", "Opened", "2026-10-03T09:30:00Z"),
        ("a list", "Sizes", "\"[1,2]\""),
        ("an id", "ID", ID),
        ("a source id", "Name", "Cava"),
    ] {
        let target = || {
            if key == "a source id" {
                items()
            } else {
                rows()
            }
        };
        let options = || match key {
            "an id" => match_options("ID"),
            _ => keyed(header),
        };
        let most = if key == "a source id" { &huge } else { &long };
        let list = quoted(&too_many);
        for (path, column, refused, taken) in [
            ("too large", "Note", most.as_str(), "second"),
            ("too many values", "List", &list, "[1]"),
            ("a refused cell", "Price", "x", "2"),
        ] {
            // Its key comes before and after what refuses it.
            for (names, first, second) in [
                (
                    format!("{header},{column}"),
                    format!("{of},{refused}"),
                    format!("{of},{taken}"),
                ),
                (
                    format!("{column},{header}"),
                    format!("{refused},{of}"),
                    format!("{taken},{of}"),
                ),
            ] {
                let file = csv_of(&names, &first, &second);
                let case = format!("{key}, {path}, {names}");
                cases.push((case, Format::Csv, file, target(), options()));
            }
        }
    }
    let json = format!(r#"[{{"list":{too_many},"sizes":[1,2]}},{{"list":[1],"sizes":[1,2]}}]"#);
    cases.push((
        "a list in a JSON file".into(),
        Format::Json,
        json.into_bytes(),
        rows(),
        keyed("sizes"),
    ));
    for (case, format, file, target, options) in cases {
        let held = json!({
            "name": "Cava", "opened": "2026-10-03T09:30:00.000Z", "sizes": [1, 2], "note": "first",
        });
        let held = held.as_object().unwrap();
        let mut server = Server::new();
        server.rows.insert(
            rows_key(),
            vec![server::Row {
                id: ID.into(),
                values: held.clone(),
            }],
        );
        let source = (Some("import:wine/cellar"), Some("Cava"));
        server.items.insert(
            ID.into(),
            server::Item::new(ID, "wine", source.0, source.1, held.clone(), Vec::new(), 1),
        );
        let sheet = read(&file, format, &ReadOptions::default()).unwrap();
        let report = run(Import::new(sheet, target, options).unwrap(), &mut server, 0);
        assert_eq!(report.refused.len(), 2, "{case}: {report:?}");
        for refused in report.refused.iter() {
            let last = refused.reasons.last().unwrap().to_string();
            assert!(last.contains("appears in 2 records"), "{case}: {last}");
        }
        assert!(server.posts().is_empty(), "{case}");
        assert_eq!(&server.rows[&rows_key()][0].values, held, "{case}");
        assert_eq!(&server.items[ID].properties, held, "{case}");
    }
}

#[test]
fn a_record_of_too_many_values_is_refused_once_and_says_it_is_too_large() {
    let fields = json!({ "title": { "type": "string" }, "track": { "type": "array", "max_items": 2_000_000 } });
    let target = || Target::Items {
        type_id: "book".into(),
        fields: fields.as_object().cloned().unwrap(),
    };
    // The list itself and the title are two more, and the key and a skipped column are none.
    let record = |points: usize| {
        let track = vec!["0"; points].join(",");
        format!(r#"{{"isbn":"1","track":[{track}],"title":"a","skipped":[{track}]}}"#)
    };
    let options = || Options {
        skip: vec!["skipped".into()],
        ..shelf_options("isbn")
    };
    let reasons = |points: usize| {
        let file = format!("[{}]", record(points));
        let sheet = read(file.as_bytes(), Format::Json, &ReadOptions::default()).unwrap();
        let import = Import::new(sheet, target(), options()).unwrap();
        import.records[0].reasons.clone()
    };
    assert_eq!(*reasons(MAX_RECORD_VALUES - 2), []);
    let refused = reasons(MAX_RECORD_VALUES - 1);
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(
        refused[0].to_string(),
        "The record is too large for one row of an import, which takes at most 1000000 values, counting each one in its lists and objects."
    );
}

fn shelf_books() -> Target {
    let Value::Object(fields) = json!({
        "isbn": { "type": "string", "label": "ISBN" },
        "title": { "type": "string", "label": "Title", "required": true },
    }) else {
        unreachable!()
    };
    Target::Items {
        type_id: "book".into(),
        fields,
    }
}

fn shelf_options(key: &str) -> Options {
    Options {
        name: "shelf".into(),
        key: Some(key.into()),
        ..Options::default()
    }
}

fn match_options(column: &str) -> Options {
    Options {
        name: "shelf".into(),
        match_id: Some(column.into()),
        ..Options::default()
    }
}

#[test]
fn a_key_on_a_column_of_ids_stays_a_key_and_only_match_id_matches_ids() {
    let ids = format!("ID,Title\n{},Dune\n", CELLAR);
    let keyed_on_it = plan(&ids, shelf_books(), shelf_options("ID")).unwrap();
    assert!(matches!(keyed_on_it.key, Some(Key::Source { .. })));
    assert_eq!(keyed_on_it.routing()[0], ("ID", None));
    assert_eq!(keyed_on_it.records[0].key.as_deref(), Some(CELLAR));

    let by_id = plan(&ids, shelf_books(), match_options("ID")).unwrap();
    assert!(matches!(by_id.key, Some(Key::Id { .. })));

    let both = Options {
        match_id: Some("ID".into()),
        ..shelf_options("ID")
    };
    assert!(matches!(
        plan(&ids, shelf_books(), both),
        Err(Refusal::Choice(_))
    ));

    let codes = plan("ID,Title\n123,Dune\n", shelf_books(), match_options("ID")).unwrap_err();
    assert!(
        matches!(&codes, Refusal::Choice(why) if why.contains("not Marfa ids")),
        "{codes}"
    );

    let rows = plan(&format!("ID,Name\n{CELLAR},Rioja\n"), cellar(), keyed("ID")).unwrap_err();
    assert!(
        matches!(&rows, Refusal::Choice(why) if why.contains("match id")),
        "{rows}"
    );
    let rows = plan(
        &format!("ID,Name\n{CELLAR},Rioja\n"),
        cellar(),
        match_options("ID"),
    )
    .unwrap();
    assert!(matches!(rows.key, Some(Key::Id { .. })));
}

#[test]
fn an_item_key_sets_the_source_id_and_fills_a_field_only_when_mapped() {
    let text = "ISBN,Title\n111,Dune\n";
    let import = plan(text, shelf_books(), shelf_options("ISBN")).unwrap();
    assert_eq!(import.routing()[0], ("ISBN", None));
    assert!(import.records[0].values.get("isbn").is_none());
    assert_eq!(import.records[0].key.as_deref(), Some("111"));

    let mapped = Options {
        map: [("ISBN".to_string(), "isbn".to_string())].into(),
        ..shelf_options("ISBN")
    };
    let import = plan(text, shelf_books(), mapped).unwrap();
    assert_eq!(import.routing()[0], ("ISBN", Some("isbn")));
    assert_eq!(import.records[0].values["isbn"], json!("111"));
    assert_eq!(import.records[0].key.as_deref(), Some("111"));

    let missing = plan(text, shelf_books(), shelf_options("Code")).unwrap_err();
    assert!(missing.to_string().contains("\"Code\""), "{missing}");
}

#[test]
fn a_column_named_id_goes_to_the_id_only_when_it_holds_ids() {
    let ids = format!("ID,Title\n{},Dune\n", CELLAR);
    let by_id = plan(&ids, shelf_books(), match_options("ID")).unwrap();
    assert_eq!(by_id.routing()[0], ("ID", Some("id")));

    let codes = "ID,Title\n123,Dune\n";
    let keyed_on_it = plan(codes, shelf_books(), shelf_options("ID")).unwrap();
    assert_eq!(keyed_on_it.routing()[0], ("ID", None));
    assert_eq!(keyed_on_it.records[0].key.as_deref(), Some("123"));

    let loose = plan(codes, cellar(), Options::default()).unwrap_err();
    assert!(loose.to_string().contains("\"ID\""), "{loose}");

    let table = new_table(codes, Options::default()).unwrap_err();
    assert!(matches!(table, Refusal::Choice(why) if why.contains("not Marfa ids")));

    let table = new_table(&ids, Options::default()).unwrap();
    assert_eq!(table.routing()[0], ("ID", Some("id")));
}

#[test]
fn a_key_with_spaces_around_it_is_refused_and_a_time_key_compares_by_instant() {
    let import = plan(
        "Name,Vintage\n Rioja,2019\nFino ,2020\nCava,2021\n",
        cellar(),
        keyed("name"),
    )
    .unwrap();
    let reasons: Vec<bool> = import
        .records
        .iter()
        .map(|record| {
            record
                .reasons
                .iter()
                .any(|reason| reason.message.contains("spaces around"))
        })
        .collect();
    assert_eq!(reasons, [true, true, false]);

    let Value::Object(columns) =
        json!({ "at": { "type": "datetime", "label": "At" }, "note": { "type": "string" } })
    else {
        unreachable!()
    };
    let target = Target::Rows {
        item: CELLAR.into(),
        table: "log".into(),
        columns,
    };
    let mut server = Server::new();
    server.rows.insert(
        format!("{CELLAR}/log"),
        vec![server::Row {
            id: "01900000-0000-7000-8000-000000000001".into(),
            values: json!({ "at": "2026-07-03T09:30:00+01:00", "note": "a" })
                .as_object()
                .unwrap()
                .clone(),
        }],
    );
    let preview = preview(
        plan(
            "At,Note\n2026-07-03T08:30:00Z,b\n",
            target,
            Options {
                name: "log".into(),
                key: Some("at".into()),
                ..Options::default()
            },
        )
        .unwrap(),
        &mut server,
    );
    assert!(
        matches!(preview.records[0].outcome, Outcome::Changed(_)),
        "{preview:?}"
    );
}

#[test]
fn an_import_name_follows_the_grammar_a_source_name_has() {
    let ok = "x".repeat(64);
    for name in ["shelf", "shelf.2026_q1-a", ok.as_str()] {
        let options = Options {
            name: name.into(),
            ..shelf_options("isbn")
        };
        assert!(
            plan("ISBN,Title\n1,Dune\n", shelf_books(), options).is_ok(),
            "{name}"
        );
    }
    let too_long = "x".repeat(65);
    for name in [
        "",
        "Shelf",
        "my shelf",
        "book/shelf",
        "shelf:2",
        too_long.as_str(),
    ] {
        let options = Options {
            name: name.into(),
            ..shelf_options("isbn")
        };
        let refused = plan("ISBN,Title\n1,Dune\n", shelf_books(), options).unwrap_err();
        assert!(
            matches!(&refused, Refusal::Choice(why) if why.contains("import:<type>/<name>")),
            "{name}: {refused}"
        );
    }
}

fn refusals(shown: &Preview) -> Vec<String> {
    shown
        .records
        .iter()
        .flat_map(|record| match &record.outcome {
            Outcome::Refused(reasons) => reasons.iter().map(ToString::to_string).collect(),
            _ => Vec::new(),
        })
        .collect()
}

#[test]
fn a_new_table_says_which_text_columns_read_as_dates_and_in_which_layouts() {
    let text = "Name,Drunk,Either,Mixed,Plain,Iso
\
         Rioja,13/04/2026,03/04/2026,13/04/2026,Dry,2026-04-13\n\
         Fino,02/05/2026,05/06/2026,2026-05-02,Sweet,2026-05-02\n";
    let import = new_table(text, Options::default()).unwrap();
    let shown: Vec<(&str, &str, Vec<&str>)> = import
        .column_hints()
        .iter()
        .map(|hint| {
            (
                hint.header.as_str(),
                hint.column.as_str(),
                hint.layouts.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            ("Drunk", "drunk", vec!["DD/MM/YYYY"]),
            ("Either", "either", vec!["DD/MM/YYYY", "MM/DD/YYYY"]),
        ]
    );
    let kind = |name: &str| import.new_columns().unwrap()[name]["type"].clone();
    assert_eq!(kind("drunk"), json!("string"), "still proposed as text");
    assert_eq!(kind("iso"), json!("date"));

    // Asked for as a date, with its layout, the column is one and carries no hint.
    let chosen = new_table(
        text,
        Options {
            kinds: [("drunk".to_string(), "date".to_string())].into(),
            formats: Formats {
                column_date_formats: [("Drunk".to_string(), "DD/MM/YYYY".to_string())].into(),
                ..Formats::default()
            },
            ..Options::default()
        },
    )
    .unwrap();
    assert_eq!(
        chosen.new_columns().unwrap()["drunk"]["type"],
        json!("date")
    );
    assert!(
        chosen
            .column_hints()
            .iter()
            .all(|hint| hint.column != "drunk")
    );
    // Asked for as text, it says nothing.
    let text_kind = new_table(
        text,
        Options {
            kinds: [("drunk".to_string(), "string".to_string())].into(),
            ..Options::default()
        },
    )
    .unwrap();
    assert!(
        text_kind
            .column_hints()
            .iter()
            .all(|hint| hint.column != "drunk")
    );
}

#[test]
fn a_missing_required_column_names_the_column() {
    let missing = plan("Vintage\n2019\n", cellar(), Options::default()).unwrap();
    let shown = refusals(&preview(missing, &mut Server::new()));
    assert!(
        shown
            .iter()
            .any(|why| why.contains("\"name\"") && why.contains("required")),
        "{shown:?}"
    );
    let blank = plan("Name,Vintage\n,2019\n", cellar(), Options::default()).unwrap();
    let shown = refusals(&preview(blank, &mut Server::new()));
    assert!(
        shown
            .iter()
            .any(|why| why.contains("\"Name\"") && why.contains("\"name\" is required")),
        "{shown:?}"
    );
}

#[test]
fn an_unmatched_id_says_how_to_match_on_the_columns_own_values_in_the_imports_own_fields() {
    let text = format!("ID,Name\n{CELLAR},Rioja\n");
    let rows = refusals(&preview(
        plan(&text, cellar(), Options::default()).unwrap(),
        &mut Server::new(),
    ));
    assert!(
        rows[0].contains("set the import's `match_key` to \"ID\"")
            && rows[0].contains("map \"ID\" to a column of the table in the import's `map`")
            && rows[0].contains("own values")
            && rows[0].contains("send no `match_id`"),
        "{rows:?}"
    );
    let books = refusals(&preview(
        plan(
            &format!("ID,Title\n{CELLAR},Dune\n"),
            shelf_books(),
            match_options("ID"),
        )
        .unwrap(),
        &mut Server::new(),
    ));
    assert!(
        books[0].contains("set the import's `match_key` to \"ID\" and give it a `name`"),
        "{books:?}"
    );
    for shown in rows.iter().chain(&books) {
        assert!(!shown.contains("--"), "{shown}");
    }
}

#[test]
fn a_new_table_may_name_a_key_that_checks_the_keys_of_the_file() {
    let text = "Name,Price\nRioja,12\nRioja,13\nFino,9\n";
    let keyed_import = new_table(text, keyed("Name")).unwrap();
    let shown = preview(keyed_import, &mut Server::new());
    let counts = shown.counts;
    assert_eq!((counts.new, counts.refused), (1, 2), "{shown:?}");
    assert!(
        refusals(&shown)[0].contains("appears in"),
        "{:?}",
        refusals(&shown)
    );
    let missing = new_table(text, keyed("Nope")).unwrap_err();
    assert!(matches!(missing, Refusal::Choice(_)), "{missing}");
}

#[test]
fn a_preview_carries_the_values_of_its_first_five_new_records_only() {
    let mut text = String::from("Name,Price\n");
    for n in 1..=7 {
        text.push_str(&format!("Wine {n},{n}\n"));
    }
    let shown = preview(new_table(&text, keyed("Name")).unwrap(), &mut Server::new());
    assert_eq!(shown.counts.new, 7);
    let samples: Vec<(Option<&str>, &Value)> = shown
        .samples
        .iter()
        .map(|sample| (sample.key.as_deref(), &sample.values["price"]))
        .collect();
    assert_eq!(
        samples,
        [
            (Some("Wine 1"), &json!(1)),
            (Some("Wine 2"), &json!(2)),
            (Some("Wine 3"), &json!(3)),
            (Some("Wine 4"), &json!(4)),
            (Some("Wine 5"), &json!(5)),
        ]
    );
    assert_eq!(shown.samples[0].position, Position::Line(2));
}

fn time_options(zone: Option<&str>, layout: Option<&str>) -> Options {
    Options {
        formats: Formats {
            column_date_formats: layout
                .map(|layout| ("occurred_at".to_string(), layout.to_string()))
                .into_iter()
                .collect(),
            time_zone: zone.map(Into::into),
        },
        ..shelf_options("ISBN")
    }
}

fn own_time(text: &str, options: Options) -> Result<Option<String>, String> {
    let import = plan(text, shelf_books(), options).unwrap();
    let record = &import.records[0];
    match &record.reasons[..] {
        [] => Ok(record.occurred_at.clone()),
        reasons => Err(reasons
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(" ")),
    }
}

#[test]
fn an_occurred_at_header_goes_to_the_items_own_time_and_not_to_a_property() {
    let import = plan(
        "ISBN,Title,occurred_at\n111,Dune,2026-10-03T09:30:00Z\n",
        shelf_books(),
        shelf_options("ISBN"),
    )
    .unwrap();
    assert_eq!(import.routing()[2], ("occurred_at", Some("occurred_at")));
    let record = &import.records[0];
    assert_eq!(
        record.occurred_at.as_deref(),
        Some("2026-10-03T09:30:00.000Z")
    );
    assert!(record.values.get("occurred_at").is_none());

    let label = plan(
        "ISBN,Title,Occurred At\n111,Dune,2026-10-03T09:30:00Z\n",
        shelf_books(),
        shelf_options("ISBN"),
    )
    .unwrap();
    assert_eq!(label.routing()[2].1, Some("occurred_at"));

    let rows = plan(
        "Name,occurred_at\nRioja,2026-10-03T09:30:00Z\n",
        cellar(),
        Options::default(),
    )
    .unwrap_err();
    assert!(rows.to_string().contains("\"occurred_at\""), "{rows}");
}

#[test]
fn a_header_mapped_to_occurred_at_sets_the_items_own_time() {
    let mapped = Options {
        map: [("When".to_string(), "occurred_at".to_string())].into(),
        ..shelf_options("ISBN")
    };
    let import = plan(
        "ISBN,Title,When\n111,Dune,2026-10-03T09:30:00+01:00\n",
        shelf_books(),
        mapped,
    )
    .unwrap();
    assert_eq!(import.routing()[2], ("When", Some("occurred_at")));
    assert_eq!(
        import.records[0].occurred_at.as_deref(),
        Some("2026-10-03T08:30:00.000Z")
    );
    let unmapped = plan(
        "ISBN,Title,When\n111,Dune,2026-10-03T09:30:00Z\n",
        shelf_books(),
        shelf_options("ISBN"),
    )
    .unwrap_err();
    assert!(
        unmapped.to_string().contains("\"When\"")
            && unmapped.to_string().contains("\"occurred_at\""),
        "{unmapped}"
    );
}

#[test]
fn the_columns_an_unmatched_header_is_told_include_occurred_at() {
    let refused = plan(
        "ISBN,Title,Region\n111,Dune,Spain\n",
        shelf_books(),
        shelf_options("ISBN"),
    )
    .unwrap_err()
    .to_string();
    assert!(
        refused
            .contains("The columns are: \"id\", \"isbn\", \"title\", \"tags\", \"occurred_at\"."),
        "{refused}"
    );
}

#[test]
fn an_own_time_is_read_as_a_datetime_field_is_and_written_in_utc() {
    let row = |cell: &str| format!("ISBN,occurred_at\n111,{cell}\n");
    let zone = |name: &str| time_options(Some(name), None);
    let utc = Some("2026-10-03T08:30:00.000Z".to_string());

    for cell in [
        "2026-10-03T08:30:00Z",
        "2026-10-03T09:30:00+01:00",
        "2026-10-03T08:30:00.000+00:00",
        "2026-10-03T08:30Z",
        "2026-10-03T08:30:00.0009Z",
    ] {
        assert_eq!(
            own_time(&row(cell), time_options(None, None)),
            Ok(utc.clone()),
            "{cell}"
        );
    }
    assert_eq!(
        own_time(&row("2026-10-03 09:30:00"), zone("Europe/London")),
        Ok(utc.clone())
    );
    assert_eq!(
        own_time(&row("2026-10-03T09:30:00"), zone("Europe/London")),
        Ok(utc)
    );
}

#[test]
fn a_zoneless_own_time_is_refused_until_a_zone_is_named() {
    let text = "ISBN,occurred_at\n111,2026-10-03T09:30:00\n";
    let why = own_time(text, time_options(None, None)).unwrap_err();
    assert!(why.contains("no time zone"), "{why}");
    assert_eq!(
        own_time(text, time_options(Some("America/New_York"), None)),
        Ok(Some("2026-10-03T13:30:00.000Z".into()))
    );
}

#[test]
fn a_date_alone_is_midnight_in_the_named_zone_and_otherwise_refused() {
    let iso = "ISBN,occurred_at\n111,2026-10-03\n";
    let why = own_time(iso, time_options(None, None)).unwrap_err();
    assert!(
        why.contains("date alone") && why.contains("time zone"),
        "{why}"
    );
    assert_eq!(
        own_time(iso, time_options(Some("Europe/London"), None)),
        Ok(Some("2026-10-02T23:00:00.000Z".into()))
    );
    assert_eq!(
        own_time(iso, time_options(Some("UTC"), None)),
        Ok(Some("2026-10-03T00:00:00.000Z".into()))
    );

    let local = "ISBN,occurred_at\n111,03/10/2026\n";
    assert_eq!(
        own_time(
            local,
            time_options(Some("Europe/London"), Some("DD/MM/YYYY"))
        ),
        Ok(Some("2026-10-02T23:00:00.000Z".into()))
    );
    let why = own_time(local, time_options(None, Some("DD/MM/YYYY"))).unwrap_err();
    assert!(why.contains("no time zone"), "{why}");
}

#[test]
fn an_unclear_own_time_is_refused_with_its_column() {
    for cell in [
        "last Tuesday",
        "03/10/2026",
        "2026-10-03T25:00:00Z",
        "2026-02-30T09:30:00Z",
        "2026-10-03T09:30:00+0100",
    ] {
        let import = plan(
            &format!("ISBN,occurred_at\n111,{cell}\n"),
            shelf_books(),
            time_options(Some("UTC"), None),
        )
        .unwrap();
        let reasons = &import.records[0].reasons;
        assert_eq!(reasons.len(), 1, "{cell}: {reasons:?}");
        assert_eq!(reasons[0].header.as_deref(), Some("occurred_at"), "{cell}");
        assert_eq!(reasons[0].column.as_deref(), Some("occurred_at"), "{cell}");
        assert!(import.records[0].occurred_at.is_none(), "{cell}");
    }
    let refused = plan(
        "ISBN,occurred_at\n111,\"[1]\"\n",
        shelf_books(),
        shelf_options("ISBN"),
    )
    .unwrap();
    assert_eq!(refused.records[0].reasons.len(), 1);
}

#[test]
fn an_own_time_outside_the_years_zero_to_9999_in_utc_says_so_and_a_malformed_one_does_not() {
    for cell in [
        "9999-12-31T23:30:00-01:00",
        "9999-12-31T23:59-01:00",
        "0000-01-01T00:30:00+01:00",
    ] {
        let why = own_time(
            &format!("ISBN,occurred_at\n111,{cell}\n"),
            time_options(None, None),
        )
        .unwrap_err();
        assert!(
            why.contains("outside the years 0000 to 9999"),
            "{cell}: {why}"
        );
    }
    let why = own_time(
        "ISBN,occurred_at\n111,2026-10-03T25:00:00Z\n",
        time_options(None, None),
    )
    .unwrap_err();
    assert!(!why.contains("outside the years"), "{why}");
}

#[test]
fn a_blank_own_time_leaves_the_time_as_it_is_whether_blanks_skip_or_clear() {
    for clear in [false, true] {
        let import = plan(
            "ISBN,Title,occurred_at\n111,Dune,\n",
            shelf_books(),
            Options {
                clear,
                ..shelf_options("ISBN")
            },
        )
        .unwrap();
        let record = &import.records[0];
        assert!(record.reasons.is_empty(), "clear: {clear}");
        assert_eq!(record.occurred_at, None, "clear: {clear}");
        assert!(record.values.get("occurred_at").is_none(), "clear: {clear}");
    }
}

#[test]
fn a_workbook_date_cell_is_an_own_time_in_the_named_zone() {
    let bytes = workbook(
        &[(
            "Shelf",
            vec![
                vec![X::T("ISBN"), X::T("occurred_at")],
                vec![X::T("111"), X::D(45000.5)],
            ],
        )],
        false,
    );
    let sheet = read(&bytes, Format::Xlsx, &ReadOptions::default()).unwrap();
    let import = Import::new(
        sheet.clone(),
        shelf_books(),
        time_options(Some("Europe/London"), None),
    )
    .unwrap();
    assert_eq!(
        import.records[0].occurred_at.as_deref(),
        Some("2023-03-15T12:00:00.000Z")
    );

    let zoneless = Import::new(sheet, shelf_books(), time_options(None, None)).unwrap();
    assert!(
        zoneless.records[0].reasons[0]
            .message
            .contains("no time zone")
    );
}

#[test]
fn a_tag_and_a_key_with_no_field_take_a_number_as_its_format_shows_it() {
    let read = |code: &str| {
        let mut sheet = super::csv("ISBN,Tags\n1,2\n");
        let number = crate::sheet::Cell::Formatted(42.0, code.into());
        sheet.records[0].cells = vec![number.clone(), number];
        let import = Import::new(sheet, shelf_books(), shelf_options("isbn")).unwrap();
        import.records[0].clone()
    };
    let shown = read("00000");
    assert_eq!(shown.key.as_deref(), Some("00042"));
    assert_eq!(shown.tags, Some(vec!["00042".to_string()]));

    let refused = read("0,000");
    assert_eq!(refused.key, None);
    let columns: Vec<_> = refused
        .reasons
        .iter()
        .map(|reason| {
            (
                reason.header.as_deref(),
                reason.message.contains("\"0,000\""),
            )
        })
        .collect();
    assert_eq!(columns, [(Some("Tags"), true), (Some("ISBN"), true)]);
}

#[test]
fn a_key_in_every_record_is_refused_with_one_short_shared_message() {
    const ROWS: usize = 100_000;
    let mut text = String::from("Name,Vintage\n");
    for _ in 0..ROWS {
        text.push_str("Rioja,2019\n");
    }
    let import = plan(&text, cellar(), keyed("name")).unwrap();
    let refused = |at: usize| import.records[at].reasons.clone();
    let (first, last) = (refused(0), refused(ROWS - 1));
    assert_eq!(
        first[0].message.as_ref(),
        format!(
            "The key \"Rioja\" appears in {ROWS} records: line 2, line 3, line 4, line 5, line 6, and {} more. Each record needs its own key.",
            ROWS - 5
        )
    );
    assert!(std::sync::Arc::ptr_eq(&first[0].message, &last[0].message));
    assert_eq!(preview(import, &mut Server::new()).counts.refused, ROWS);
}

fn alike(count: usize) -> Vec<String> {
    (0..count)
        .map(|mut n| {
            let mut header = String::from("a");
            loop {
                header.push(char::from_u32(0x3B1 + (n % 24) as u32).unwrap());
                n /= 24;
                if n == 0 {
                    break header;
                }
            }
        })
        .collect()
}

#[test]
fn headers_that_clean_to_one_name_are_named_apart_in_linear_time() {
    let headers = alike(crate::read::MAX_HEADERS);
    let text = format!(
        "{}\n{}\n",
        headers.join(","),
        vec!["1"; headers.len()].join(",")
    );
    let started = std::time::Instant::now();
    let refused = new_table(&text, Options::default()).unwrap_err();
    assert!(
        started.elapsed() < std::time::Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(
        refused.to_string(),
        format!(
            "The file has {} columns, and a table holds at most 64. Skip some, or split the file.",
            crate::read::MAX_HEADERS
        )
    );

    let few = alike(3);
    let import = new_table(&format!("{}\n1,2,3\n", few.join(",")), Options::default()).unwrap();
    assert_eq!(
        kinds(&import),
        [
            pair("a", "integer"),
            pair("a_2", "integer"),
            pair("a_3", "integer")
        ]
    );
}

#[test]
fn an_inexact_number_in_a_cell_is_refused_under_its_column_in_items_and_in_rows() {
    let Value::Object(fields) = json!({
        "title": { "type": "string", "label": "Title" },
        "count": { "type": "integer", "label": "Count" },
        "extra": { "type": "object", "label": "Extra" },
        "sizes": { "type": "array", "label": "Sizes", "items": { "type": "number" } },
    }) else {
        unreachable!()
    };
    let items = Target::Items {
        type_id: "book".into(),
        fields: fields.clone(),
    };
    let rows = Target::Rows {
        item: CELLAR.into(),
        table: "books".into(),
        columns: fields,
    };
    let text = "Title,Count,Extra,Sizes\n\
        a,9007199254740993,,\n\
        b,,\"{\"\"n\"\": 9007199254740993}\",\n\
        c,,\"{\"\"a/b~c\"\": {\"\"title\"\": [1, 9007199254740993]}}\",\n\
        d,,,\"[1, 9007199254740993]\"\n\
        e,1,\"{\"\"n\"\": 1}\",[1]\n";
    for target in [items, rows] {
        let import = plan(text, target, shelf_options("Title")).unwrap();
        let named: Vec<Vec<(Option<&str>, Option<&str>)>> = import
            .records
            .iter()
            .map(|record| {
                record
                    .reasons
                    .iter()
                    .map(|reason| (reason.header.as_deref(), reason.column.as_deref()))
                    .collect()
            })
            .collect();
        assert_eq!(
            named,
            [
                vec![(Some("Count"), Some("count"))],
                vec![(Some("Extra"), Some("extra"))],
                vec![(Some("Extra"), Some("extra"))],
                vec![(Some("Sizes"), Some("sizes"))],
                vec![],
            ]
        );
    }
}

#[test]
fn a_reason_quotes_the_start_of_a_long_value() {
    let long = "é".repeat(5_000);
    let text = format!("Name,Vintage,Price,Opened\nRioja,{long},{long},{long}\n");
    let import = plan(&text, cellar(), Options::default()).unwrap();
    let reasons = &import.records[0].reasons;
    assert_eq!(reasons.len(), 3);
    for reason in reasons.iter() {
        assert!(
            reason
                .message
                .contains(&format!("\"{}…\"", "é".repeat(200)))
        );
        assert!(reason.message.chars().count() < 500, "{reason}");
    }
}

#[test]
fn a_long_header_is_shown_cut_and_names_its_column_whole_or_as_it_is_shown() {
    let (region, note) = ("r".repeat(300), format!("{}note", "n".repeat(300)));
    let shown = format!("{}…", "r".repeat(200));
    let twin = format!("{}twin", "n".repeat(300));
    let text = format!("Name,{region},{note},{twin}\nRioja,Spain,x,y\n");
    for named in [&region, &shown] {
        let options = Options {
            map: [(named.clone(), "note".to_string())].into(),
            skip: vec![note.clone(), twin.clone()],
            ..keyed(named)
        };
        let import = plan(&text, cellar(), options).unwrap();
        assert_eq!(import.routing()[1], (shown.as_str(), Some("note")));
        assert_eq!(import.records[0].key.as_deref(), Some("Spain"));
    }
    // Two headers that are shown alike are told apart only whole.
    let both = Options {
        skip: vec![format!("{}…", "n".repeat(200))],
        ..Options::default()
    };
    let refused = plan(&text, cellar(), both).unwrap_err();
    assert!(refused.to_string().contains("has no column"), "{refused}");
}

#[test]
fn a_refused_record_keeps_its_reasons_only_where_a_list_can_show_them() {
    let text = format!("Name,Vintage,Price\n{}", "Rioja,x,y\n".repeat(LISTED + 1));
    let import = plan(&text, cellar(), Options::default()).unwrap();
    let reasons = |at: usize| import.records[at].reasons.len();
    assert_eq!(
        (reasons(0), reasons(LISTED - 1), reasons(LISTED)),
        (2, 2, 1)
    );

    // What Marfa holds is judged later, and counts toward the same lists.
    let text = format!("Vintage\n{}", "2019\n".repeat(LISTED + 1));
    let preview = preview(
        plan(&text, cellar(), Options::default()).unwrap(),
        &mut Server::new(),
    );
    assert_eq!(preview.counts.refused, LISTED + 1);
    let said = |at: usize| match &preview.records[at].outcome {
        Outcome::Refused(reasons) => reasons[0].to_string(),
        other => panic!("{other:?}"),
    };
    assert!(said(LISTED - 1).contains("\"name\" is required"));
    assert_eq!(preview.records.len(), LISTED);
}

#[test]
fn an_import_told_to_stop_ends_before_its_last_record() {
    let options = Options {
        stop: std::sync::Arc::new(true.into()),
        ..Options::default()
    };
    let stopped = plan("Name\nRioja\n", cellar(), options).unwrap_err();
    assert_eq!(stopped, Refusal::Stopped);
}

#[test]
fn an_import_has_the_room_that_the_open_previews_leave_it() {
    let beside = |others: u64| {
        let options = Options {
            held_by_others: others,
            ..keyed("name")
        };
        plan("Name,Vintage\nRioja,2019\nFino,2020\n", cellar(), options)
    };
    let holds = beside(0).unwrap().room.spent;
    assert_eq!(beside(MAX_KEPT_BYTES - holds).unwrap().room.spent, holds);
    let refused = beside(MAX_KEPT_BYTES - holds + 1).unwrap_err();
    assert_eq!(refused.code(), "too_much_text");
    assert!(
        refused
            .to_string()
            .contains("Confirm or cancel those previews"),
        "{refused}"
    );
}

#[test]
fn as_many_names_as_a_request_holds_find_their_headers_in_linear_time() {
    let headers: Vec<String> = (0..crate::read::MAX_HEADERS)
        .map(|at| format!("h{at}"))
        .collect();
    let text = format!(
        "{}\n{}\n",
        headers.join(","),
        vec!["1"; headers.len()].join(",")
    );
    let kept = headers.len() - 1;
    let options = Options {
        skip: (0..90_000).map(|at| format!("h{}", at % kept)).collect(),
        ..Options::default()
    };
    let started = std::time::Instant::now();
    let import = new_table(&text, options).unwrap();
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(kinds(&import), [pair(&headers[kept], "integer")]);
}

#[test]
fn a_long_list_of_tags_is_shown_by_its_start() {
    let mut server = Server::new();
    let tags: Vec<String> = (0..60).map(|at| format!("tag {at}")).collect();
    let id = "01900000-0000-7000-8000-000000000001";
    let title = json!({ "title": "Dune" }).as_object().unwrap().clone();
    let source = Some("import:book/shelf");
    server.items.insert(
        id.into(),
        server::Item::new(id, "book", source, Some("1"), title, tags.clone(), 1),
    );
    let text = format!("ISBN,Title,Tags\n1,Dune,\"{},more\"\n", tags.join(","));
    let preview = preview(
        plan(&text, shelf_books(), shelf_options("isbn")).unwrap(),
        &mut server,
    );
    let Outcome::Changed(changes) = &preview.records[0].outcome else {
        panic!("{:?}", preview.records[0])
    };
    let start = r#"["tag 0","tag 1","tag 2","#;
    for shown in [&changes[0].current, &changes[0].file] {
        let shown = shown.as_str().unwrap();
        assert!(shown.starts_with(start) && shown.ends_with('…'), "{shown}");
        assert_eq!(shown.chars().count(), 201);
    }
}
