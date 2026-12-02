use serde_json::json;

use super::workbook::{X, workbook};
use super::*;
use crate::import::Key;
use crate::{Formats, Outcome, Position};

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
    assert_eq!(preview.counts().new, 1);
}

#[test]
fn an_ambiguous_date_needs_a_format_and_then_follows_it() {
    let text = "Name,Opened\nRioja,03/04/2026\n";
    for (format, expected) in [("DD/MM/YYYY", "2026-04-03"), ("MM/DD/YYYY", "2026-03-04")] {
        let options = Options {
            formats: Formats {
                date_format: Some(format.into()),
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
    assert!(!import.records[0].values.contains_key("isbn"));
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
fn an_unmatched_id_says_how_to_match_on_the_columns_own_values() {
    let text = format!("ID,Name\n{CELLAR},Rioja\n");
    let rows = refusals(&preview(
        plan(&text, cellar(), Options::default()).unwrap(),
        &mut Server::new(),
    ));
    assert!(
        rows[0].contains("--match-key ID --map ID=<column>") && rows[0].contains("own values"),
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
    assert!(books[0].contains("--match-key ID --as <name>"), "{books:?}");
}

#[test]
fn a_new_table_may_name_a_key_that_checks_the_keys_of_the_file() {
    let text = "Name,Price\nRioja,12\nRioja,13\nFino,9\n";
    let keyed_import = new_table(text, keyed("Name")).unwrap();
    let shown = preview(keyed_import, &mut Server::new());
    let counts = shown.counts();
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
    assert_eq!(shown.counts().new, 7);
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
    assert_eq!(
        new_table("Name\nA\n", keyed("Name")).unwrap().key_header(),
        Some("Name")
    );
}
