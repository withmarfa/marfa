use clap::Parser;
use serde_json::{Value, json};

use super::args::{ExportFormat, export_format, path_piece};
use super::fake::{self, Fake, Script};
use super::show::{
    Preview, Report, Undoing, counted, preview_text, qualified, report_json, report_text,
};
use super::{Given, Place, Rerun, finishing, rerun_maps};
use crate::error::{CliError, Exit};

fn parse(words: &[&str]) -> Result<crate::Cli, clap::Error> {
    let mut line = vec!["marfa"];
    line.extend_from_slice(words);
    crate::Cli::try_parse_from(line)
}

fn refused_as_usage(words: &[&str]) -> bool {
    parse(words).is_err_and(|error| error.exit_code() == 2)
}

fn typed<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).unwrap()
}

#[test]
fn an_export_takes_its_format_from_the_flag_then_the_extension_then_csv() {
    let at = |name: &str| Some(std::path::PathBuf::from(name));
    assert_eq!(
        export_format(Some(ExportFormat::Tsv), at("a.csv").as_deref()),
        "tsv"
    );
    assert_eq!(export_format(None, at("a.JSONL").as_deref()), "jsonl");
    assert_eq!(export_format(None, at("a.json").as_deref()), "json");
    assert_eq!(export_format(None, at("a.xlsx").as_deref()), "xlsx");
    assert_eq!(export_format(None, at("a.dat").as_deref()), "csv");
    assert_eq!(export_format(None, None), "csv");
}

#[test]
fn an_id_or_table_name_that_would_change_a_path_is_a_usage_error() {
    assert!(path_piece("wine_list-2.v1", "the table name").is_ok());
    for bad in ["", "a/b", "..%2f", "a b", "a?x=1"] {
        assert!(
            matches!(path_piece(bad, "the table name"), Err(CliError::Usage(_))),
            "{bad:?} was taken"
        );
    }
}

#[test]
fn the_import_options_that_cannot_go_together_are_usage_errors() {
    let wine = ["rows", "import", "--new-table", "Wine", "wine.csv"];
    assert!(parse(&wine).is_ok());
    for extra in [&["--match-id", "ID"][..], &["--preview", "--yes"][..]] {
        let mut words = wine.to_vec();
        words.extend_from_slice(extra);
        assert!(refused_as_usage(&words), "{extra:?} was taken");
    }
    assert!(refused_as_usage(&[
        "rows",
        "import",
        "wine.csv",
        "--kind",
        "Year=integer"
    ]));
    assert!(refused_as_usage(&[
        "items",
        "import",
        "--type",
        "user.book",
        "books.csv"
    ]));
}

#[test]
fn a_new_table_takes_a_key_so_that_a_run_that_stopped_can_be_run_again() {
    assert!(
        parse(&[
            "rows",
            "import",
            "--new-table",
            "Wine",
            "wine.csv",
            "--match-key",
            "Name"
        ])
        .is_ok()
    );
}

#[test]
fn an_items_export_names_what_to_write_and_a_view_stands_alone() {
    assert!(refused_as_usage(&["items", "export"]));
    assert!(parse(&["items", "export", "--type", "user.book"]).is_ok());
    assert!(parse(&["items", "export", "--view", "v1"]).is_ok());
    assert!(refused_as_usage(&[
        "items",
        "export",
        "--view",
        "v1",
        "--type",
        "user.book"
    ]));
    assert!(refused_as_usage(&[
        "items", "export", "--view", "v1", "--filter", "a=1"
    ]));
}

fn flags(words: &[&str]) -> super::args::ImportArgs {
    #[derive(clap::Parser)]
    struct Words {
        #[command(flatten)]
        args: super::args::ImportArgs,
    }
    let mut line = vec!["import"];
    line.extend_from_slice(words);
    Words::try_parse_from(line).unwrap().args
}

#[test]
fn the_fields_an_import_sends_hold_each_option_and_a_pair_named_twice_is_a_usage_error() {
    let args = flags(&[
        "--map",
        "a=b=name",
        "--skip",
        "Notes",
        "--match-key",
        "Name",
        "--blanks",
        "clear",
        "--date-format",
        "Due=DD/MM/YYYY",
        "--time-zone",
        "Europe/London",
    ]);
    let fields = args.fields(&["Year=integer".into()]).unwrap();
    assert_eq!(
        Value::Object(fields),
        json!({
            "map": { "a=b": "name" },
            "skip": ["Notes"],
            "match_key": "Name",
            "kinds": { "Year": "integer" },
            "blanks": "clear",
            "date_formats": { "Due": "DD/MM/YYYY" },
            "time_zone": "Europe/London",
        })
    );
    assert!(flags(&[]).fields(&[]).unwrap().is_empty());
    for words in [
        &["--map", "Name=a", "--map", "Name=b"][..],
        &["--map", "Name"][..],
        &["--date-format", "=DD"][..],
    ] {
        assert!(
            matches!(flags(words).fields(&[]), Err(CliError::Usage(_))),
            "{words:?} was taken"
        );
    }
}

#[test]
fn the_format_comes_from_the_flag_or_the_extension_and_an_unknown_one_is_a_usage_error() {
    let path = std::path::Path::new;
    assert_eq!(flags(&[]).format_of(path("a.CSV")).unwrap().word(), "csv");
    assert_eq!(
        flags(&[]).format_of(path("a.ndjson")).unwrap().word(),
        "jsonl"
    );
    assert_eq!(
        flags(&["--format", "tsv"])
            .format_of(path("a.txt"))
            .unwrap()
            .word(),
        "tsv"
    );
    assert!(matches!(
        flags(&[]).format_of(path("a.txt")),
        Err(CliError::Usage(message)) if message.contains("--format")
    ));
}

#[test]
fn a_sheet_for_a_text_file_and_an_encoding_for_a_workbook_are_usage_errors() {
    let read = |flag: &str, value: &str, file: &str| {
        flags(&[flag, value]).format_of(std::path::Path::new(file))
    };
    for (flag, value, file) in [
        ("--sheet", "Sheet1", "wines.csv"),
        ("--sheet", "Sheet1", "wines.json"),
        ("--encoding", "windows-1252", "wines.xlsx"),
    ] {
        let error = read(flag, value, file).expect_err("the flag does not fit the file");
        assert!(
            matches!(&error, CliError::Usage(message) if message.contains(flag)),
            "{flag} for {file}: {error:?}"
        );
    }
    // The witness: the same flags with a file they fit are taken.
    assert!(read("--sheet", "Sheet1", "wines.xlsx").is_ok());
    assert!(read("--encoding", "windows-1252", "wines.csv").is_ok());
}

fn previewed() -> Preview {
    typed(fake::preview(json!([
        { "position": "line 2", "key": null, "outcome": "new" },
        {
            "position": "line 3",
            "key": "Rioja",
            "outcome": "changed",
            "changes": [{ "field": "price", "in_marfa": 12, "from_file": 14 }],
        },
        { "position": "line 4", "key": null, "outcome": "unchanged" },
        {
            "position": "line 5",
            "key": null,
            "outcome": "refused",
            "reasons": ["column \"Year\" reads as a date two ways"],
        },
    ])))
}

fn text(preview: &Preview) -> Vec<String> {
    preview_text(preview, &[], "rows")
}

#[test]
fn the_preview_counts_each_kind_and_shows_a_change_as_marfa_holds_it_and_as_the_file_says_it() {
    let mut preview = previewed();
    preview.columns.push(super::show::Column {
        header: "Notes".into(),
        to: None,
    });
    let lines = text(&preview);
    assert_eq!(
        lines[0],
        "4 rows read: 1 new, 1 changed, 1 already as the file says, 1 refused."
    );
    let all = lines.join("\n");
    assert!(all.contains("Name to name, Notes left out"), "{all}");
    assert!(all.contains("price: in Marfa 12, from file 14"));
    assert!(all.contains("line 5"));
    assert!(all.contains("column \"Year\" reads as a date two ways"));
}

#[test]
fn a_column_an_import_links_is_shown_going_to_its_links() {
    let mut preview: Preview = typed(json!({
        "counts": { "new": 1, "changed": 0, "unchanged": 0, "refused": 0 },
        "columns": [{ "header": "Author", "to": null }, { "header": "Name", "to": "title" }],
        "records": [{
            "position": "line 2", "key": "1", "outcome": "new",
            "links": [{ "header": "Author", "edge_type": "about", "named": "Austen", "action": "add", "to_id": "item-a" }],
        }],
        "link_counts": { "add": 1, "move": 0, "remove": 0 },
    }));
    let links = [("Author".to_string(), "about".to_string())];
    let all = preview_text(&preview, &links, "items").join("\n");
    assert!(all.contains("Author to links of type about"), "{all}");
    assert!(
        all.contains("Links: 1 to add, 0 to move, 0 to remove."),
        "{all}"
    );
    assert!(
        all.contains("    about: add a link to item-a, for \"Austen\""),
        "{all}"
    );
    preview.link_counts = None;
    let none = preview_text(&preview, &[], "items").join("\n");
    assert!(!none.contains("Links:"), "{none}");
}

#[test]
fn a_preview_the_server_lists_in_part_says_so_instead_of_promising_every_record() {
    let records: Vec<Value> = (0..30)
        .map(|n| json!({ "position": format!("line {}", n + 2), "key": null, "outcome": "refused", "reasons": ["bad"] }))
        .collect();
    let mut value = fake::preview(json!(records));
    value["counts"]["refused"] = json!(5000);
    value["records_total"] = json!(5000);
    value["records_listed"] = json!(false);
    let all = text(&typed(value.clone())).join("\n");
    assert!(all.contains("Refused, and not saved (5000):"), "{all}");
    assert!(
        all.contains("and 4975 more; --json lists more of them"),
        "{all}"
    );
    value["records_listed"] = json!(true);
    value["counts"]["refused"] = json!(30);
    value["records_total"] = json!(30);
    let whole = text(&typed(value)).join("\n");
    assert!(
        whole.contains("and 5 more; --json lists every record"),
        "{whole}"
    );
}

#[test]
fn stored_text_with_control_characters_never_reaches_the_terminal_raw() {
    let preview: Preview = typed(json!({
        "counts": { "new": 1, "changed": 1, "unchanged": 0, "refused": 0 },
        "records": [{
            "position": "line 2", "key": "a\u{1b}[31mb", "outcome": "changed",
            "changes": [{ "field": "name", "in_marfa": "x\u{1b}[2Jy", "from_file": "z" }],
        }],
        "samples": [{ "position": "line 3", "key": "k\u{1b}[1m", "values": { "na\u{1b}[2Jme": "v\u{1b}[31m" } }],
    }));
    assert!(!text(&preview).join("\n").contains('\u{1b}'));

    // A header a hint names is printed inside a command to copy: with a control
    // character in it, no command is offered, and nothing raw is printed.
    let hinted: Preview = typed(json!({
        "column_hints": [
            { "header": "Due\u{1b}[2J", "column": "due", "date_layouts": ["DD/MM/YYYY"] },
            { "header": "Paid\u{202e}", "column": "paid", "date_layouts": ["DD/MM/YYYY", "MM/DD/YYYY"] },
            { "header": "Sent", "column": "sent", "date_layouts": ["DD/MM/YYYY"] },
        ],
    }));
    let shown = text(&hinted).join("\n");
    assert!(
        !shown.contains('\u{1b}') && !shown.contains('\u{202e}'),
        "{shown:?}"
    );
    assert!(
        !shown.contains("--kind Due") && !shown.contains("--kind 'Due"),
        "{shown}"
    );
    assert!(
        !shown.contains("--kind Paid") && !shown.contains("--kind 'Paid"),
        "{shown}"
    );
    assert!(shown.contains("--kind Sent=date"), "{shown}");
}

#[test]
fn a_date_column_proposed_as_text_says_how_to_make_it_a_date_column() {
    let preview: Preview = typed(json!({
        "column_hints": [
            { "header": "Due date", "column": "due_date", "date_layouts": ["DD/MM/YYYY"] },
            { "header": "Seen", "column": "seen", "date_layouts": ["DD/MM/YYYY", "MM/DD/YYYY"] },
        ],
    }));
    let all = text(&preview).join("\n");
    assert!(
        all.contains(
            "Due date looks like dates (DD/MM/YYYY): add --kind 'Due date'=date --date-format 'Due date'=DD/MM/YYYY to make it a date column."
        ),
        "{all}"
    );
    assert!(
        all.contains(
            "Seen looks like dates, but the file does not say whether they are DD/MM/YYYY or MM/DD/YYYY: add --kind Seen=date --date-format Seen=LAYOUT"
        ),
        "{all}"
    );
    assert!(
        !text(&Preview::default())
            .join("\n")
            .contains("looks like dates")
    );
}

fn new_records(count: usize) -> Preview {
    let records: Vec<Value> = (0..count)
        .map(|n| json!({ "position": format!("line {}", n + 2), "key": null, "outcome": "new" }))
        .collect();
    let mut value = fake::preview(json!(records));
    value["samples"] = (0..count.min(5))
        .map(|n| {
            let values: serde_json::Map<String, Value> = (0..6)
                .map(|column| (format!("c{column}"), json!(format!("value {n}"))))
                .collect();
            json!({ "position": format!("line {}", n + 2), "key": (n == 0).then_some("first"), "values": values })
        })
        .collect();
    typed(value)
}

#[test]
fn a_count_takes_the_singular_noun_at_one_and_the_plural_otherwise() {
    assert_eq!(counted(0, "rows"), "0 rows");
    assert_eq!(counted(1, "rows"), "1 row");
    assert_eq!(counted(2, "items"), "2 items");
    assert_eq!(qualified(1, "new", "items"), "1 new item");
    assert_eq!(qualified(3, "changed", "rows"), "3 changed rows");
    let mut one = new_records(1);
    one.samples.clear();
    assert!(
        text(&one)[0].starts_with("1 row read: 1 new,"),
        "{:?}",
        text(&one)
    );
}

#[test]
fn the_preview_shows_up_to_five_new_records_with_their_values_and_says_how_many_more() {
    let all = text(&new_records(2)).join("\n");
    assert!(
        all.contains("To be added (2), with the values the file gives:"),
        "{all}"
    );
    assert!(
        all.contains("line 2 (key \"first\"): c0 \"value 0\", c1 \"value 0\", c2 \"value 0\", c3 \"value 0\", and 2 more"),
        "{all}"
    );
    assert!(all.contains("line 3: c0 \"value 1\""), "{all}");
    assert!(!all.contains("--json lists every record"), "{all}");

    let many = text(&new_records(8)).join("\n");
    assert!(
        many.contains("To be added (8), the first 5 with the values the file gives:"),
        "{many}"
    );
    assert!(many.contains("line 6: c0"), "{many}");
    assert!(!many.contains("line 7: c0"), "{many}");
    assert!(
        many.contains("and 3 more; --json lists every record"),
        "{many}"
    );
    assert!(!text(&previewed()).join("\n").contains("To be added"));
}

fn rows_undoing() -> Undoing {
    Undoing::Rows {
        item: "it".into(),
        table: "wines".into(),
    }
}

fn books_undoing() -> Undoing {
    Undoing::Items {
        type_id: "user.book".into(),
        name: "books".into(),
    }
}

#[test]
fn the_report_names_each_batch_to_undo_and_each_changed_items_versions() {
    let report: Report = typed(fake::report(json!({
        "created": 2,
        "updated": 1,
        "refused": [{ "position": "row 9", "reasons": [] }],
        "undo": {
            "row_batches": ["batch-1", "batch-2"],
            "created_items": ["item-a"],
            "changed_items": [{ "id": "item-b", "version_before": 3, "version_after": 4 }],
            "added_links": ["edge-a"],
            "moved_links": [{ "edge_id": "edge-b", "from_to_id": "item-c", "to_id": "item-d" }],
            "removed_links": [{ "edge_type": "about", "from_id": "item-e", "to_id": "item-f" }],
        },
        "totals": { "refused": 1 },
    })));
    let rows = report_text(&report, "rows", &rows_undoing(), None).join("\n");
    assert!(
        rows.contains("Saved 2 new rows and 1 changed row; 0 rows were already as the file says.")
    );
    assert!(rows.contains("marfa rows undo it wines batch-1"));
    assert!(rows.contains("marfa rows undo it wines batch-2"));
    assert!(rows.contains("item-b: version 3 to 4"));
    assert!(rows.contains("item-a"));
    assert!(rows.contains("Links added (1)"), "{rows}");
    assert!(rows.contains("  edge-a"), "{rows}");
    assert!(rows.contains("edge-b: item-c to item-d"), "{rows}");
    assert!(rows.contains("item-e about item-f"), "{rows}");
    assert!(rows.contains("row 9"));
    let items = report_text(&report, "items", &books_undoing(), None).join("\n");
    assert!(!items.contains("marfa rows undo"));
}

#[test]
fn a_report_counts_what_the_server_left_off_its_lists() {
    let marks: Vec<Value> = (0..3)
        .map(|n| json!({ "position": format!("line {n}"), "key": null, "note": "refused" }))
        .collect();
    let report: Report = typed(fake::report(json!({
        "failed": marks,
        "totals": { "failed": 1200 },
    })));
    let text = report_text(&report, "rows", &rows_undoing(), None).join("\n");
    assert!(
        text.contains("Refused by Marfa when sent (1200):"),
        "{text}"
    );
    assert!(
        text.contains("and 1197 more; --json lists more of them"),
        "{text}"
    );
}

#[test]
fn a_long_list_of_created_items_names_the_source_bound_to_their_type() {
    let created: Vec<String> = (0..60).map(|n| format!("item-{n}")).collect();
    let report: Report = typed(fake::report(
        json!({ "undo": { "created_items": created } }),
    ));
    let text = report_text(&report, "items", &books_undoing(), None).join("\n");
    assert!(
        text.contains("has the source import:user.book/books"),
        "{text}"
    );
}

#[test]
fn the_ids_of_what_an_import_made_are_listed_one_to_a_line_up_to_fifty() {
    let changed: Vec<Value> = (0..51)
        .map(|n| json!({ "id": format!("changed-{n}"), "version_before": 1, "version_after": 2 }))
        .collect();
    let report: Report = typed(fake::report(json!({ "undo": {
        "created_items": (0..60).map(|n| format!("item-{n}")).collect::<Vec<_>>(),
        "changed_items": changed,
        "row_batches": (0..51).map(|n| format!("batch-{n}")).collect::<Vec<_>>(),
    } })));
    let items = report_text(&report, "items", &books_undoing(), None);
    assert!(items.contains(&"  item-0".to_string()), "{items:?}");
    assert!(items.contains(&"  item-49".to_string()), "{items:?}");
    assert!(!items.contains(&"  item-50".to_string()), "{items:?}");
    assert!(items.contains(&"  and 10 more; --json lists every id".to_string()));
    assert!(items.iter().any(|line| line.starts_with("  changed-49:")));
    assert!(!items.iter().any(|line| line.starts_with("  changed-50:")));
    assert!(items.contains(&"  and 1 more; --json lists every id".to_string()));
    let rows = report_text(&report, "rows", &rows_undoing(), None);
    assert!(rows.contains(&"  marfa rows undo it wines batch-49".to_string()));
    assert!(!rows.contains(&"  marfa rows undo it wines batch-50".to_string()));
    assert!(rows.contains(&"  and 1 more; --json lists every batch".to_string()));
}

fn stopped_after_saving() -> Report {
    typed(fake::report(json!({
        "created": 3,
        "not_attempted": 4,
        "complete": false,
        "stopped": "Canceled. What was saved before then stands, and the rest was not sent.",
    })))
}

fn unsent() -> Report {
    typed(fake::report(json!({
        "not_attempted": 5,
        "complete": false,
        "stopped": "Canceled.",
    })))
}

fn with_table(report: Report, table: &str) -> Report {
    Report {
        table: Some(table.into()),
        ..report
    }
}

fn new_place() -> Place {
    Place::NewTable {
        title: "Wine list".into(),
        kinds: vec!["Year=integer".into()],
    }
}

fn keyed() -> Rerun {
    Rerun {
        keyed: true,
        ..Rerun::default()
    }
}

fn rows_place() -> Place {
    Place::Rows {
        item: "it".into(),
        table: "wines".into(),
    }
}

#[test]
fn a_stopped_import_that_holds_a_key_prints_the_command_that_finishes_it() {
    let args = flags(&[
        "--match-key",
        "Name",
        "--blanks",
        "clear",
        "--date-format",
        "Due=DD/MM/YYYY",
        "--yes",
    ]);
    let given = Given {
        links: &[],
        file: "my wines.csv",
        flags: &args,
    };
    let finish = finishing(&stopped_after_saving(), &rows_place(), &given, &keyed()).unwrap();
    assert_eq!(
        finish.command.as_deref(),
        Some(
            "marfa rows import it wines 'my wines.csv' --match-key Name --date-format Due=DD/MM/YYYY --blanks clear --yes"
        )
    );
    assert!(
        finish.note.contains("found again by the key"),
        "{}",
        finish.note
    );

    let items = Place::Items {
        type_id: "user.book".into(),
        name: "books".into(),
    };
    let given = Given {
        links: &[],
        file: "books.csv",
        flags: &args,
    };
    let finish = finishing(&stopped_after_saving(), &items, &given, &keyed()).unwrap();
    assert_eq!(
        finish.command.as_deref(),
        Some(
            "marfa items import --type user.book --as books books.csv --match-key Name --date-format Due=DD/MM/YYYY --blanks clear --yes"
        )
    );

    let finish = finishing(&stopped_after_saving(), &rows_place(), &given, &keyed());
    let lines = report_text(
        &stopped_after_saving(),
        "rows",
        &rows_undoing(),
        finish.as_ref(),
    );
    assert!(
        lines
            .last()
            .unwrap()
            .starts_with("  marfa rows import it wines books.csv"),
        "{lines:?}"
    );
    let document = report_json(&fake::report(json!({})), finish.as_ref());
    assert_eq!(
        document["finish"]["command"].as_str(),
        finish.unwrap().command.as_deref()
    );
    assert!(document["finish"]["note"].is_string());
}

#[test]
fn a_stopped_import_with_rows_saved_and_no_key_says_a_second_run_would_add_them_again() {
    let args = flags(&[]);
    let given = Given {
        links: &[],
        file: "wine.csv",
        flags: &args,
    };
    let unkeyed = Rerun::default();
    let finish = finishing(&stopped_after_saving(), &rows_place(), &given, &unkeyed).unwrap();
    assert_eq!(finish.command, None);
    assert!(
        finish.note.contains("would add them again"),
        "{}",
        finish.note
    );
    assert!(finish.note.contains("--match-key"), "{}", finish.note);

    let made = with_table(stopped_after_saving(), "table-1");
    let finish = finishing(&made, &new_place(), &given, &unkeyed).unwrap();
    assert_eq!(finish.command, None);
    assert!(
        finish.note.contains("marfa items trash table-1"),
        "{}",
        finish.note
    );

    // Nothing saved and no key: the same command is safe to run again.
    let finish = finishing(&unsent(), &rows_place(), &given, &unkeyed).unwrap();
    assert_eq!(
        finish.command.as_deref(),
        Some("marfa rows import it wines wine.csv")
    );
    assert!(
        finish.note.starts_with("Nothing was saved"),
        "{}",
        finish.note
    );
}

#[test]
fn a_new_table_that_was_made_is_finished_against_that_table_and_one_that_was_not_is_run_again() {
    let args = flags(&["--match-key", "Name"]);
    let given = Given {
        links: &[],
        file: "wine.csv",
        flags: &args,
    };
    let made = with_table(stopped_after_saving(), "table-1");
    let finish = finishing(&made, &new_place(), &given, &keyed()).unwrap();
    assert_eq!(
        finish.command.as_deref(),
        Some("marfa rows import table-1 table wine.csv --match-key Name")
    );
    let finish = finishing(&unsent(), &new_place(), &given, &keyed()).unwrap();
    assert_eq!(
        finish.command.as_deref(),
        Some(
            "marfa rows import --new-table 'Wine list' --kind Year=integer wine.csv --match-key Name"
        )
    );
    assert!(finish.note.contains("No table was made"), "{}", finish.note);
}

#[test]
fn a_table_that_may_have_been_made_is_checked_before_any_command_is_offered() {
    let args = flags(&["--match-key", "Name"]);
    let given = Given {
        links: &[],
        file: "wine.csv",
        flags: &args,
    };
    let maybe = Report {
        table_maybe: Some("table-9".into()),
        ..unsent()
    };
    let finish = finishing(&maybe, &new_place(), &given, &keyed()).unwrap();
    assert_eq!(finish.command, None);
    assert!(
        finish.note.contains("marfa items get table-9"),
        "{}",
        finish.note
    );
    assert!(!finish.note.contains("run again"), "{}", finish.note);
    assert!(!finish.note.contains("same command"), "{}", finish.note);
}

#[test]
fn a_new_table_keyed_by_its_id_column_is_started_again_not_run_into_the_table() {
    let args = flags(&[]);
    let given = Given {
        links: &[],
        file: "wine.csv",
        flags: &args,
    };
    let by_id = Rerun {
        id_keyed: true,
        ..Rerun::default()
    };
    let made = with_table(stopped_after_saving(), "table-1");
    let finish = finishing(&made, &new_place(), &given, &by_id).unwrap();
    assert_eq!(finish.command, None);
    assert!(
        finish.note.contains("commands above") && finish.note.contains("marfa items trash table-1"),
        "{}",
        finish.note
    );
    assert!(finish.note.contains("same command"), "{}", finish.note);

    let empty = with_table(unsent(), "table-1");
    let finish = finishing(&empty, &new_place(), &given, &by_id).unwrap();
    assert_eq!(finish.command, None);
    assert!(!finish.note.contains("commands above"), "{}", finish.note);
    assert!(
        finish.note.contains("marfa items trash table-1"),
        "{}",
        finish.note
    );
}

#[test]
fn a_new_table_run_against_the_table_names_the_columns_the_first_run_made() {
    let args = flags(&["--match-key", "Name"]);
    let given = Given {
        links: &[],
        file: "wine.csv",
        flags: &args,
    };
    let made = with_table(stopped_after_saving(), "table-1");
    let rerun = Rerun {
        keyed: true,
        maps: vec![("A very long header".into(), "a_very_long_header".into())],
        ..Rerun::default()
    };
    let finish = finishing(&made, &new_place(), &given, &rerun).unwrap();
    assert_eq!(
        finish.command.as_deref(),
        Some(
            "marfa rows import table-1 table wine.csv --map 'A very long header=a_very_long_header' --match-key Name"
        )
    );
    // The run from the start makes the columns the same way, so it needs none.
    let finish = finishing(&unsent(), &new_place(), &given, &rerun).unwrap();
    assert!(
        !finish.command.unwrap().contains("--map"),
        "{}",
        finish.note
    );

    // A header holding a control character cannot be printed in a command.
    let rerun = Rerun {
        keyed: true,
        maps: vec![("Bad\u{1b}[2J".into(), "bad".into())],
        ..Rerun::default()
    };
    let finish = finishing(&made, &new_place(), &given, &rerun).unwrap();
    assert_eq!(finish.command, None);
    assert!(!finish.note.contains('\u{1b}'));
}

#[test]
fn a_rerun_names_a_header_the_table_would_not_find_and_leaves_the_rest() {
    let long = "x".repeat(120);
    let short_name = "x".repeat(64);
    // A header past 100 characters is cut in its label, so only its name
    // finds the column; a header that folds to another's name keeps its label.
    let preview: Preview = typed(json!({
        "columns": [
            { "header": "Name", "to": "name" },
            { "header": "Order date", "to": "order_date" },
            { "header": long, "to": short_name },
            { "header": "a b", "to": "a_b" },
            { "header": "A-B", "to": "a_b_2" },
        ],
        "new_table": { "title": "T", "columns": [
            "name (integer)", "order_date (integer)", format!("{short_name} (integer)"),
            "a_b (integer)", "a_b_2 (integer)",
        ] },
    }));
    let maps = rerun_maps(&preview, &flags(&[]));
    let named: Vec<&str> = maps.iter().map(|(header, _)| header.as_str()).collect();
    assert_eq!(named, [long.as_str()], "{maps:?}");
    assert_eq!(maps[0].1.len(), 64);

    let preview: Preview = typed(json!({
        "columns": [{ "header": "Name", "to": "wine_name" }, { "header": "Year", "to": "year" }],
        "new_table": { "title": "T", "columns": ["wine_name (string)", "year (integer)"] },
    }));
    assert_eq!(
        rerun_maps(&preview, &flags(&["--map", "Name=wine_name"])),
        [("Name".to_string(), "wine_name".to_string())]
    );
}

#[test]
fn a_rerun_is_keyed_by_a_match_flag_or_a_column_sent_to_id() {
    let by_id: Preview = typed(json!({ "columns": [{ "header": "id", "to": "id" }] }));
    let plain: Preview = typed(json!({ "columns": [{ "header": "Name", "to": "name" }] }));
    assert!(Rerun::of(&by_id, &rows_place(), &flags(&[])).keyed);
    assert!(!Rerun::of(&plain, &rows_place(), &flags(&[])).keyed);
    assert!(Rerun::of(&plain, &rows_place(), &flags(&["--match-key", "Name"])).keyed);
    let new_by_id = Rerun::of(&by_id, &new_place(), &flags(&[]));
    assert!(new_by_id.id_keyed && !new_by_id.keyed);
    let new_keyed = Rerun::of(&by_id, &new_place(), &flags(&["--match-key", "Name"]));
    assert!(new_keyed.keyed && !new_keyed.id_keyed);
}

#[test]
fn a_record_marfa_refused_or_left_unsettled_leaves_a_finishing_command_and_a_complete_run_none() {
    let args = flags(&["--match-key", "Name"]);
    let given = Given {
        links: &[],
        file: "wine.csv",
        flags: &args,
    };
    let mark = json!([{ "position": "line 2", "key": "Alba", "note": "refused" }]);
    let failed: Report = typed(fake::report(
        json!({ "failed": mark, "totals": { "failed": 1 } }),
    ));
    let unsettled: Report = typed(fake::report(
        json!({ "unsettled": mark, "totals": { "unsettled": 1 } }),
    ));
    for report in [&failed, &unsettled] {
        assert!(finishing(report, &rows_place(), &given, &keyed()).is_some());
    }
    let done: Report = typed(fake::report(json!({ "created": 2 })));
    assert!(finishing(&done, &rows_place(), &given, &keyed()).is_none());
    let lines = report_text(&done, "rows", &rows_undoing(), None);
    assert!(!lines.iter().any(|line| line.contains("marfa rows import")));
    assert!(report_json(&fake::report(json!({})), None)["finish"].is_null());
}

#[test]
fn a_report_with_no_account_of_records_says_only_what_stopped_it_and_offers_no_rerun() {
    let args = flags(&[]);
    let given = Given {
        links: &[],
        file: "wine.csv",
        flags: &args,
    };
    let stopped = "The server stopped while this transfer was writing. What was saved before then could not be read, so some records may be saved.";
    let value = json!({ "saved": true, "complete": false, "stopped": stopped });
    let report: Report = typed(value.clone());
    assert!(!report.accounted());
    for place in [
        rows_place(),
        Place::NewTable {
            title: "Wines".into(),
            kinds: vec![],
        },
    ] {
        let finish = finishing(&report, &place, &given, &keyed()).unwrap();
        assert!(finish.command.is_none());
        let text = report_text(&report, "rows", &rows_undoing(), Some(&finish)).join("\n");
        assert!(text.contains(stopped), "{text}");
        assert!(
            text.contains("Check what was imported before you import again"),
            "{text}"
        );
        for claim in [
            "Saved",
            "Nothing was saved",
            "same command",
            "marfa rows import",
        ] {
            assert!(!text.contains(claim), "{text}");
        }
    }
    let shown = report_json(&value, None);
    assert!(shown.get("created").is_none() && shown.get("totals").is_none());
}

mod driving {
    use super::*;

    fn folder() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn csv(dir: &tempfile::TempDir) -> String {
        let path = dir.path().join("wines.csv");
        std::fs::write(&path, "Name\nAlba\nBruno\n").unwrap();
        path.display().to_string()
    }

    fn run(fake: &Fake, words: &[&str]) -> Result<Exit, CliError> {
        let mut line = vec!["marfa", "--json", "--url", &fake.url, "--key", "marfa_k1_x"];
        line.extend_from_slice(words);
        crate::run(crate::Cli::try_parse_from(line).unwrap())
    }

    fn import(fake: &Fake, file: &str, extra: &[&str]) -> Result<Exit, CliError> {
        let mut words = vec!["rows", "import", "it", "wines", file];
        words.extend_from_slice(extra);
        run(fake, &words)
    }

    fn two_new() -> Value {
        fake::preview(json!([
            { "position": "line 2", "key": null, "outcome": "new" },
            { "position": "line 3", "key": null, "outcome": "new" },
        ]))
    }

    #[test]
    fn a_preview_cancels_the_transfer_and_exits_1_only_when_a_record_is_refused() {
        let dir = folder();
        let file = csv(&dir);
        let fake = Fake::start(Script {
            preview: two_new(),
            ..Script::default()
        });
        assert_eq!(import(&fake, &file, &["--preview"]).unwrap(), Exit::Done);
        assert_eq!(fake.phase(), "canceled");
        assert_eq!(fake.said("POST", "/confirm"), 0);
        let start = fake
            .asked()
            .into_iter()
            .find(|request| request.path() == "/transfers")
            .unwrap();
        let body: Value = serde_json::from_str(&start.body).unwrap();
        assert_eq!(
            body,
            json!({ "import": { "blob": fake::HASH, "format": "csv", "item": "it", "table": "wines" } })
        );
        assert!(start.header("idempotency-key").is_some());

        let refused = Fake::start(Script {
            preview: fake::preview(json!([
                { "position": "line 2", "key": null, "outcome": "refused", "reasons": ["bad"] },
            ])),
            ..Script::default()
        });
        assert_eq!(
            import(&refused, &file, &["--preview"]).unwrap(),
            Exit::Refused
        );
        assert_eq!(refused.phase(), "canceled");
    }

    #[test]
    fn yes_confirms_the_preview_and_a_complete_report_exits_0() {
        let dir = folder();
        let file = csv(&dir);
        let fake = Fake::start(Script {
            preview: two_new(),
            writing: 2,
            report: fake::report(json!({ "created": 2, "undo": { "row_batches": ["b1"] } })),
            ..Script::default()
        });
        assert_eq!(import(&fake, &file, &["--yes"]).unwrap(), Exit::Done);
        assert_eq!(fake.phase(), "completed");
        assert_eq!(fake.said("POST", "/confirm"), 1);
        assert_eq!(fake.said("POST", "/cancel"), 0);
    }

    #[test]
    fn without_yes_and_with_no_terminal_nothing_is_saved_and_the_preview_is_canceled() {
        let dir = folder();
        let file = csv(&dir);
        let fake = Fake::start(Script {
            preview: two_new(),
            ..Script::default()
        });
        let error = import(&fake, &file, &[]).unwrap_err();
        assert!(matches!(error, CliError::Usage(_)), "{error:?}");
        assert_eq!(fake.phase(), "canceled");
        assert_eq!(fake.said("POST", "/confirm"), 0);
    }

    #[test]
    fn a_record_refused_when_written_exits_1() {
        let dir = folder();
        let file = csv(&dir);
        let fake = Fake::start(Script {
            preview: two_new(),
            report: fake::report(json!({
                "created": 1,
                "complete": false,
                "failed": [{ "position": "line 3", "key": null, "note": "refused" }],
                "totals": { "failed": 1 },
            })),
            ..Script::default()
        });
        assert_eq!(import(&fake, &file, &["--yes"]).unwrap(), Exit::Refused);
    }

    #[test]
    fn a_transfer_that_fails_names_its_code_and_message() {
        let dir = folder();
        let file = csv(&dir);
        let error = json!({ "code": "sheet_needed", "message": "The workbook has several sheets. Name one." });
        let reading = Fake::start(Script {
            fail_reading: true,
            error: Some(error.clone()),
            ..Script::default()
        });
        let refused = import(&reading, &file, &["--yes"]).unwrap_err();
        assert_eq!(refused.exit(), Exit::Refused);
        let said = refused.to_string();
        assert!(
            said.contains("sheet_needed") && said.contains("several sheets"),
            "{said}"
        );

        let writing = Fake::start(Script {
            preview: two_new(),
            end: "failed",
            error: Some(json!({ "code": "transfer_stopped", "message": "The import stopped." })),
            report: fake::report(json!({ "created": 1, "complete": false, "not_attempted": 1 })),
            ..Script::default()
        });
        let refused = import(&writing, &file, &["--yes"]).unwrap_err();
        assert_eq!(refused.exit(), Exit::Refused);
        assert!(
            refused.to_string().contains("transfer_stopped"),
            "{refused}"
        );
    }

    #[test]
    fn a_read_that_drops_is_sent_again_without_a_second_start_or_confirm() {
        let dir = folder();
        let file = csv(&dir);
        let fake = Fake::start(Script {
            preview: two_new(),
            drop_read: Some(2),
            report: fake::report(json!({ "created": 2 })),
            ..Script::default()
        });
        assert_eq!(import(&fake, &file, &["--yes"]).unwrap(), Exit::Done);
        assert_eq!(fake.said("POST", "/transfers"), 1);
        assert_eq!(fake.said("POST", "/confirm"), 1);
    }

    fn export_script(file: &[u8]) -> Script {
        Script {
            report: fake::export_report(json!({ "records": 2, "size_bytes": file.len() })),
            file: file.to_vec(),
            ..Script::default()
        }
    }

    fn export_fake(file: &[u8]) -> Fake {
        Fake::start(export_script(file))
    }

    #[test]
    fn an_export_to_a_file_replaces_what_was_there_once_the_whole_file_arrived() {
        let dir = folder();
        let path = dir.path().join("out.csv");
        std::fs::write(&path, "before\n").unwrap();
        let output = path.display().to_string();
        let words = ["rows", "export", "it", "wines", "--output", &output];

        let whole = export_fake(b"name\nAlba\nBruno\n");
        run(&whole, &words).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "name\nAlba\nBruno\n"
        );
        let start = whole
            .asked()
            .into_iter()
            .find(|request| request.path() == "/transfers")
            .unwrap();
        let body: Value = serde_json::from_str(&start.body).unwrap();
        assert_eq!(
            body,
            json!({ "export": { "format": "csv", "item": "it", "table": "wines" } })
        );
    }

    #[test]
    fn an_export_to_standard_output_fetches_the_finished_file() {
        let fake = export_fake(b"name\nAlba\n");
        run(
            &fake,
            &[
                "items",
                "export",
                "--type",
                "user.book",
                "--format",
                "jsonl",
            ],
        )
        .unwrap();
        assert_eq!(fake.said("GET", "/file"), 1);
        let start = fake
            .asked()
            .into_iter()
            .find(|request| request.path() == "/transfers")
            .unwrap();
        let body: Value = serde_json::from_str(&start.body).unwrap();
        assert_eq!(
            body,
            json!({ "export": { "format": "jsonl", "type": "user.book" } })
        );
    }

    #[test]
    fn an_export_that_fails_names_its_error_and_fetches_no_file() {
        let fake = Fake::start(Script {
            end: "failed",
            error: Some(
                json!({ "code": "invalid_export", "message": "The items are of more than one type: a (1), b (1). Name the one to export, and nothing was written." }),
            ),
            report: fake::export_report(
                json!({ "complete": false, "stopped": "x", "size_bytes": null }),
            ),
            ..Script::default()
        });
        let error = run(&fake, &["items", "export", "--filter", "a=1"]).unwrap_err();
        assert!(error.to_string().contains("more than one type"), "{error}");
        assert_eq!(fake.said("GET", "/file"), 0);
    }

    const CHILD: &str = "MARFA_TEST_TRANSFER_CHILD";

    /// Runs `body` in a process of its own, since the stop it raises stays raised, with `env` set there, and answers that process's standard output and error once it passed.
    fn apart_with(
        name: &str,
        env: &[(&str, &str)],
        body: impl FnOnce(),
    ) -> Option<(String, String)> {
        if std::env::var(CHILD).as_deref() == Ok(name) {
            body();
            return None;
        }
        let ran = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                &format!("commands::transfer::tests::driving::{name}"),
                "--nocapture",
            ])
            .env(CHILD, name)
            .envs(env.iter().copied())
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&ran.stderr).into_owned();
        let stdout = String::from_utf8_lossy(&ran.stdout).into_owned();
        assert!(ran.status.success(), "{stdout}{stderr}");
        assert!(stdout.contains("1 passed"), "{stdout}{stderr}");
        Some((stdout, stderr))
    }

    /// As `apart_with`, with nothing set, answering only the standard error.
    fn apart(name: &str, body: impl FnOnce()) -> Option<String> {
        apart_with(name, &[], body).map(|(_, stderr)| stderr)
    }

    fn goes_on() -> String {
        format!("goes on in Marfa: marfa transfers show {}", fake::ID)
    }

    #[test]
    fn a_withheld_preview_cancels_the_import_and_confirms_nothing() {
        let dir = folder();
        let shown = Fake::start(Script {
            preview: two_new(),
            ..Script::default()
        });
        import(&shown, &csv(&dir), &["--yes"]).unwrap();
        assert_eq!(shown.said("POST", "/confirm"), 1);

        let fake = Fake::start(Script {
            preview: two_new(),
            withheld: true,
            ..Script::default()
        });
        let refused = import(&fake, &csv(&dir), &["--yes"]).unwrap_err();
        assert!(refused.to_string().contains("withheld"), "{refused}");
        assert_eq!(fake.said("POST", "/confirm"), 0);
        assert_eq!(fake.said("POST", "/cancel"), 1);
    }

    #[test]
    fn a_withheld_export_report_fetches_no_file() {
        let fake = Fake::start(Script {
            report: fake::export_report(json!({ "records": 1 })),
            file: b"name\nAlba\n".to_vec(),
            withheld: true,
            ..Script::default()
        });
        let refused = run(&fake, &["items", "export", "--type", "user.book"]).unwrap_err();
        assert!(refused.to_string().contains("withheld"), "{refused}");
        assert_eq!(fake.said("GET", "/file"), 0);
    }

    #[test]
    fn a_ctrl_c_whose_cancel_fails_while_the_file_is_read_still_names_the_transfer() {
        let name = "a_ctrl_c_whose_cancel_fails_while_the_file_is_read_still_names_the_transfer";
        let said = apart(name, || {
            let dir = folder();
            let fake = Fake::start(Script {
                reading: 3,
                stop_at_read: Some(1),
                refuse_cancel: true,
                ..Script::default()
            });
            assert!(import(&fake, &csv(&dir), &["--yes"]).is_err());
            assert_eq!(crate::interrupt::status(1), crate::interrupt::INTERRUPTED);
        });
        if let Some(said) = said {
            assert!(said.contains(&goes_on()), "{said}");
        }
    }

    #[test]
    fn a_ctrl_c_whose_cancel_fails_while_it_writes_still_names_the_transfer() {
        let name = "a_ctrl_c_whose_cancel_fails_while_it_writes_still_names_the_transfer";
        let said = apart(name, || {
            let dir = folder();
            let fake = Fake::start(Script {
                preview: two_new(),
                writing: 5,
                stop_at_read: Some(3),
                refuse_cancel: true,
                ..Script::default()
            });
            assert!(import(&fake, &csv(&dir), &["--yes"]).is_err());
            assert_eq!(crate::interrupt::status(1), crate::interrupt::INTERRUPTED);
            assert_eq!(fake.said("POST", "/confirm"), 1);
        });
        if let Some(said) = said {
            assert!(said.contains(&goes_on()), "{said}");
        }
    }

    #[test]
    fn a_ctrl_c_whose_cancel_fails_while_an_export_is_read_still_names_the_transfer() {
        let name = "a_ctrl_c_whose_cancel_fails_while_an_export_is_read_still_names_the_transfer";
        let said = apart(name, || {
            let fake = Fake::start(Script {
                reading: 3,
                stop_at_read: Some(1),
                refuse_cancel: true,
                ..Script::default()
            });
            assert!(run(&fake, &["rows", "export", "it", "wines"]).is_err());
            assert_eq!(crate::interrupt::status(1), crate::interrupt::INTERRUPTED);
        });
        if let Some(said) = said {
            assert!(said.contains(&goes_on()), "{said}");
            assert!(said.contains("The export goes on"), "{said}");
        }
    }

    #[test]
    fn a_ctrl_c_while_the_export_file_is_silent_stops_at_once_and_leaves_no_file() {
        let name = "a_ctrl_c_while_the_export_file_is_silent_stops_at_once_and_leaves_no_file";
        apart(name, || {
            let dir = folder();
            let path = dir.path().join("out.csv");
            std::fs::write(&path, "before\n").unwrap();
            let output = path.display().to_string();
            let fake = Fake::start(Script {
                report: fake::export_report(json!({ "records": 2, "size_bytes": 16 })),
                file: b"name\nAlba\nBruno\n".to_vec(),
                stall_file: true,
                ..Script::default()
            });
            let began = std::time::Instant::now();
            run(
                &fake,
                &["rows", "export", "it", "wines", "--output", &output],
            )
            .unwrap();
            assert!(
                began.elapsed() < std::time::Duration::from_secs(10),
                "{:?}",
                began.elapsed()
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "before\n");
            let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
            assert_eq!(left.len(), 1, "a partial file was left behind");
        });
    }

    #[test]
    fn a_wait_the_server_asks_for_past_the_retry_budget_fails_at_once() {
        let dir = folder();
        let file = csv(&dir);
        let fake = Fake::start(Script {
            reading: 3,
            limit_read: Some(1),
            ..Script::default()
        });
        let (sent, ran) = std::sync::mpsc::channel();
        let url = fake.url.clone();
        std::thread::spawn(move || {
            let line = [
                "marfa",
                "--json",
                "--url",
                &url,
                "--key",
                "marfa_k1_x",
                "rows",
                "import",
                "it",
                "wines",
                &file,
                "--yes",
            ];
            let _ = sent.send(crate::run(crate::Cli::try_parse_from(line).unwrap()).is_err());
        });
        let failed = ran
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("the command waited out the server's hour");
        assert!(failed);
        assert_eq!(fake.said("POST", "/confirm"), 0);
    }

    #[test]
    fn a_file_larger_than_a_transfer_reads_is_refused_before_it_is_sent() {
        let dir = folder();
        let path = dir.path().join("huge.csv");
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(64 * 1024 * 1024 + 1).unwrap();
        let fake = Fake::start(Script::default());
        let error = import(&fake, &path.display().to_string(), &["--yes"]).unwrap_err();
        assert_eq!(error.exit(), Exit::Refused);
        assert!(error.to_string().contains("67108865 bytes"), "{error}");
        assert_eq!(fake.said("POST", "/blobs"), 0);
    }

    const RETRY_BUDGET: &str = "MARFA_TEST_TRANSFER_RETRY_MS";
    const QUEUE_NOTICE: &str = "MARFA_TEST_TRANSFER_QUEUE_MS";
    const FILE: &[u8] = b"MARKER-first-row\nAlba\nBruno\n";

    fn started_line() -> String {
        format!(
            "Transfer {id} started: marfa transfers show {id} reads it.",
            id = fake::ID
        )
    }

    fn shown_to_the_end(said: &str) {
        assert!(said.contains(&started_line()), "{said}");
    }

    #[test]
    fn the_transfer_is_named_on_standard_error_as_soon_as_the_start_answers() {
        let name = "the_transfer_is_named_on_standard_error_as_soon_as_the_start_answers";
        let said = apart_with(name, &[], || {
            let dir = folder();
            let fake = Fake::start(Script {
                preview: two_new(),
                ..Script::default()
            });
            assert_eq!(import(&fake, &csv(&dir), &["--yes"]).unwrap(), Exit::Done);
        });
        if let Some((printed, said)) = said {
            shown_to_the_end(&said);
            assert_eq!(said.matches(&started_line()).count(), 1, "{said}");
            assert!(!printed.contains("started:"), "{printed}");
        }
    }

    #[test]
    fn a_start_answer_that_is_cut_and_then_held_is_sent_again_and_makes_one_transfer() {
        let name = "a_start_answer_that_is_cut_and_then_held_is_sent_again_and_makes_one_transfer";
        let said = apart(name, || {
            let dir = folder();
            let fake = Fake::start(Script {
                preview: two_new(),
                cut_start: 1,
                in_flight: 1,
                ..Script::default()
            });
            assert_eq!(import(&fake, &csv(&dir), &["--yes"]).unwrap(), Exit::Done);
            assert_eq!(fake.said("POST", "/transfers"), 3);
            assert_eq!(fake.made(), 1);
            assert_eq!(fake.said("POST", "/confirm"), 1);
        });
        if let Some(said) = said {
            assert_eq!(said.matches(&started_line()).count(), 1, "{said}");
        }
    }

    #[test]
    fn a_start_still_held_when_the_budget_ends_is_sent_once_more() {
        let name = "a_start_still_held_when_the_budget_ends_is_sent_once_more";
        apart_with(name, &[(RETRY_BUDGET, "0")], || {
            let dir = folder();
            let fake = Fake::start(Script {
                preview: two_new(),
                in_flight: 1,
                ..Script::default()
            });
            assert_eq!(import(&fake, &csv(&dir), &["--yes"]).unwrap(), Exit::Done);
            assert_eq!(fake.said("POST", "/transfers"), 2);
            assert_eq!(fake.made(), 1);
        });
    }

    #[test]
    fn a_start_held_through_the_last_send_says_a_transfer_may_have_started() {
        let name = "a_start_held_through_the_last_send_says_a_transfer_may_have_started";
        let said = apart_with(name, &[(RETRY_BUDGET, "0")], || {
            let dir = folder();
            let fake = Fake::start(Script {
                preview: two_new(),
                in_flight: 2,
                ..Script::default()
            });
            assert!(import(&fake, &csv(&dir), &["--yes"]).is_err());
            assert_eq!(fake.said("POST", "/transfers"), 2);
        });
        if let Some((_, said)) = said {
            assert!(said.contains("may have started"), "{said}");
            assert!(said.contains("marfa transfers list"), "{said}");
        }
    }

    #[test]
    fn a_start_whose_answer_is_lost_every_time_says_a_transfer_may_have_started() {
        let name = "a_start_whose_answer_is_lost_every_time_says_a_transfer_may_have_started";
        let said = apart_with(name, &[(RETRY_BUDGET, "600")], || {
            let dir = folder();
            let fake = Fake::start(Script {
                cut_start: usize::MAX,
                ..Script::default()
            });
            assert!(import(&fake, &csv(&dir), &["--yes"]).is_err());
            assert!(fake.said("POST", "/transfers") > 1);
            assert_eq!(fake.made(), 1);
        });
        if let Some((_, said)) = said {
            assert!(said.contains("may have started"), "{said}");
            assert!(said.contains("marfa transfers list"), "{said}");
            assert!(!said.contains("started: marfa transfers show"), "{said}");
        }
    }

    #[test]
    fn a_start_whose_answer_was_lost_and_then_refused_says_a_transfer_may_have_started() {
        let name =
            "a_start_whose_answer_was_lost_and_then_refused_says_a_transfer_may_have_started";
        let said = apart_with(name, &[(RETRY_BUDGET, "600")], || {
            let dir = folder();
            let fake = Fake::start(Script {
                cut_start: 1,
                break_start: true,
                ..Script::default()
            });
            assert!(import(&fake, &csv(&dir), &["--yes"]).is_err());
            assert_eq!(fake.said("POST", "/transfers"), 2);
            assert_eq!(fake.made(), 1);
        });
        if let Some((_, said)) = said {
            assert!(said.contains("may have started"), "{said}");
            assert!(said.contains("marfa transfers list"), "{said}");
        }
    }

    #[test]
    fn a_start_refused_with_no_answer_lost_says_nothing_of_a_transfer_that_may_have_started() {
        let name =
            "a_start_refused_with_no_answer_lost_says_nothing_of_a_transfer_that_may_have_started";
        let said = apart_with(name, &[(RETRY_BUDGET, "600")], || {
            let dir = folder();
            let limited = Fake::start(Script {
                limit_start: true,
                ..Script::default()
            });
            assert!(import(&limited, &csv(&dir), &["--yes"]).is_err());
            assert_eq!(limited.said("POST", "/transfers"), 1);
            assert_eq!(limited.made(), 0);
            let broken = Fake::start(Script {
                break_start: true,
                ..Script::default()
            });
            assert!(import(&broken, &csv(&dir), &["--yes"]).is_err());
            assert_eq!(broken.said("POST", "/transfers"), 1);
        });
        if let Some((_, said)) = said {
            assert!(!said.contains("may have started"), "{said}");
            assert!(said.contains("3600 seconds"), "{said}");
        }
    }

    #[test]
    fn a_confirm_that_is_refused_is_never_canceled_and_the_import_is_said_to_stay_previewed() {
        let name =
            "a_confirm_that_is_refused_is_never_canceled_and_the_import_is_said_to_stay_previewed";
        let said = apart(name, || {
            let dir = folder();
            let fake = Fake::start(Script {
                preview: two_new(),
                refuse_confirm: true,
                ..Script::default()
            });
            assert!(import(&fake, &csv(&dir), &["--yes"]).is_err());
            assert_eq!(fake.said("POST", "/cancel"), 0);
            assert_eq!(fake.phase(), "previewed");
        });
        if let Some(said) = said {
            assert!(said.contains("was not confirmed"), "{said}");
            assert!(
                said.contains(&format!(
                    "stays previewed in Marfa until marfa transfers cancel {} stops it or it expires",
                    fake::ID
                )),
                "{said}"
            );
            assert!(!said.contains("goes on in Marfa"), "{said}");
        }
    }

    #[test]
    fn a_confirm_answer_that_is_cut_and_never_read_back_names_the_transfer_and_cancels_nothing() {
        let name = "a_confirm_answer_that_is_cut_and_never_read_back_names_the_transfer_and_cancels_nothing";
        let said = apart_with(name, &[(RETRY_BUDGET, "600")], || {
            let dir = folder();
            let fake = Fake::start(Script {
                preview: two_new(),
                cut_confirm: true,
                fail_reads_after_confirm: true,
                ..Script::default()
            });
            assert!(import(&fake, &csv(&dir), &["--yes"]).is_err());
            assert_eq!(fake.said("POST", "/confirm"), 1);
            assert_eq!(fake.said("POST", "/cancel"), 0);
            assert_eq!(fake.phase(), "writing");
        });
        if let Some((_, said)) = said {
            assert!(said.contains(&goes_on()), "{said}");
            assert!(!said.contains("was not confirmed"), "{said}");
        }
    }

    #[test]
    fn a_preview_left_without_a_terminal_whose_cancel_fails_names_the_transfer() {
        let name = "a_preview_left_without_a_terminal_whose_cancel_fails_names_the_transfer";
        let said = apart(name, || {
            let dir = folder();
            let fake = Fake::start(Script {
                preview: two_new(),
                refuse_cancel: true,
                ..Script::default()
            });
            assert!(import(&fake, &csv(&dir), &[]).is_err());
            assert_eq!(fake.said("POST", "/cancel"), 1);
        });
        if let Some(said) = said {
            assert!(said.contains(&goes_on()), "{said}");
        }
    }

    #[test]
    fn an_export_that_cannot_be_followed_and_cannot_be_canceled_names_the_transfer() {
        let name = "an_export_that_cannot_be_followed_and_cannot_be_canceled_names_the_transfer";
        let said = apart(name, || {
            let fake = Fake::start(Script {
                limit_read: Some(1),
                refuse_cancel: true,
                ..export_script(FILE)
            });
            assert!(run(&fake, &["rows", "export", "it", "wines"]).is_err());
            assert_eq!(fake.said("POST", "/cancel"), 1);
        });
        if let Some(said) = said {
            assert!(said.contains(&goes_on()), "{said}");
            assert!(said.contains("The export goes on"), "{said}");
        }
    }

    #[test]
    fn a_cancel_after_a_follow_that_used_its_budget_is_sent_once() {
        let name = "a_cancel_after_a_follow_that_used_its_budget_is_sent_once";
        let said = apart_with(name, &[(RETRY_BUDGET, "600")], || {
            let fake = Fake::start(Script {
                limit_read: Some(1),
                cut_cancel: true,
                ..export_script(FILE)
            });
            assert!(run(&fake, &["rows", "export", "it", "wines"]).is_err());
            assert_eq!(fake.said("POST", "/cancel"), 1);
        });
        if let Some((_, said)) = said {
            assert!(said.contains("The export goes on"), "{said}");
        }
    }

    #[test]
    fn a_preview_left_without_a_terminal_sends_its_cancel_again_while_the_answer_is_cut() {
        let name =
            "a_preview_left_without_a_terminal_sends_its_cancel_again_while_the_answer_is_cut";
        apart_with(name, &[(RETRY_BUDGET, "600")], || {
            let dir = folder();
            let fake = Fake::start(Script {
                preview: two_new(),
                cut_cancel: true,
                ..Script::default()
            });
            assert!(import(&fake, &csv(&dir), &[]).is_err());
            assert!(fake.said("POST", "/cancel") > 1);
        });
    }

    #[test]
    fn an_output_that_cannot_be_written_sends_no_start() {
        let dir = folder();
        let missing = dir.path().join("none").join("out.csv");
        let words = [
            "rows",
            "export",
            "it",
            "wines",
            "--output",
            &missing.display().to_string(),
        ];
        let fake = export_fake(FILE);
        let error = run(&fake, &words).unwrap_err();
        assert!(error.to_string().contains("out.csv"), "{error}");
        assert_eq!(fake.said("POST", "/transfers"), 0);

        let witness = dir.path().join("out.csv").display().to_string();
        let fake = export_fake(FILE);
        let words = ["rows", "export", "it", "wines", "--output", &witness];
        run(&fake, &words).unwrap();
        assert_eq!(fake.said("POST", "/transfers"), 1);
    }

    #[test]
    fn a_download_cut_mid_stream_is_fetched_again_and_the_file_is_whole() {
        let dir = folder();
        let path = dir.path().join("out.csv");
        std::fs::write(&path, "before\n").unwrap();
        let output = path.display().to_string();
        let fake = Fake::start(Script {
            cut_file: 2,
            short_file: 1,
            ..export_script(FILE)
        });
        run(
            &fake,
            &["rows", "export", "it", "wines", "--output", &output],
        )
        .unwrap();
        assert_eq!(fake.said("GET", "/file"), 4);
        assert_eq!(std::fs::read(&path).unwrap(), FILE);
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(left.len(), 1, "a partial file was left behind");
    }

    #[test]
    fn a_download_that_stays_short_writes_nothing_and_names_the_transfer() {
        let name = "a_download_that_stays_short_writes_nothing_and_names_the_transfer";
        let said = apart_with(name, &[(RETRY_BUDGET, "700")], || {
            let dir = folder();
            let path = dir.path().join("out.csv");
            std::fs::write(&path, "before\n").unwrap();
            let output = path.display().to_string();
            let fake = Fake::start(Script {
                short_file: usize::MAX,
                ..export_script(FILE)
            });
            assert!(
                run(
                    &fake,
                    &["rows", "export", "it", "wines", "--output", &output]
                )
                .is_err()
            );
            assert!(fake.said("GET", "/file") > 1);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "before\n");
            let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
            assert_eq!(left.len(), 1, "a partial file was left behind");
        });
        if let Some((_, said)) = said {
            assert!(
                said.contains(&format!("marfa transfers file {}", fake::ID)),
                "{said}"
            );
        }
    }

    #[test]
    fn a_file_longer_than_the_export_reports_is_refused_and_not_fetched_again() {
        let name = "a_file_longer_than_the_export_reports_is_refused_and_not_fetched_again";
        let said = apart(name, || {
            let dir = folder();
            let path = dir.path().join("out.csv");
            let output = path.display().to_string();
            let fake = Fake::start(Script {
                report: fake::export_report(json!({ "records": 2, "size_bytes": 4 })),
                file: FILE.to_vec(),
                ..Script::default()
            });
            let error = run(
                &fake,
                &["rows", "export", "it", "wines", "--output", &output],
            )
            .unwrap_err();
            assert!(
                error.to_string().contains("longer than the 4 bytes"),
                "{error}"
            );
            assert_eq!(fake.said("GET", "/file"), 1);
            assert!(!path.exists());
        });
        if let Some(said) = said {
            assert!(!said.contains("marfa transfers file"), "{said}");
        }
    }

    #[test]
    fn a_file_the_server_refuses_gives_the_error_alone() {
        let name = "a_file_the_server_refuses_gives_the_error_alone";
        let said = apart(name, || {
            let dir = folder();
            let path = dir.path().join("out.csv");
            let output = path.display().to_string();
            let fake = Fake::start(Script {
                refuse_file: true,
                ..export_script(FILE)
            });
            let error = run(
                &fake,
                &["rows", "export", "it", "wines", "--output", &output],
            )
            .unwrap_err();
            assert!(error.to_string().contains("no longer kept"), "{error}");
            assert_eq!(fake.said("GET", "/file"), 1);
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        });
        if let Some(said) = said {
            assert!(!said.contains("marfa transfers file"), "{said}");
        }
    }

    #[test]
    fn transfers_file_to_standard_output_writes_nothing_when_the_download_is_cut() {
        let name = "transfers_file_to_standard_output_writes_nothing_when_the_download_is_cut";
        let said = apart_with(name, &[(RETRY_BUDGET, "700")], || {
            let fake = Fake::finished_export(Script {
                cut_file: usize::MAX,
                ..export_script(FILE)
            });
            assert!(run(&fake, &["transfers", "file", fake::ID]).is_err());
            assert!(fake.said("GET", "/file") > 1);
        });
        if let Some((printed, said)) = said {
            assert!(!printed.contains("MARKER-first-row"), "{printed}");
            assert!(
                said.contains(&format!("marfa transfers file {}", fake::ID)),
                "{said}"
            );
        }
    }

    #[test]
    fn transfers_file_to_standard_output_writes_the_whole_file_once_it_is_checked() {
        let name = "transfers_file_to_standard_output_writes_the_whole_file_once_it_is_checked";
        let said = apart_with(name, &[], || {
            let fake = Fake::finished_export(Script {
                cut_file: 1,
                ..export_script(FILE)
            });
            run(&fake, &["transfers", "file", fake::ID]).unwrap();
            assert_eq!(fake.said("GET", "/file"), 2);
        });
        if let Some((printed, _)) = said {
            assert_eq!(printed.matches("MARKER-first-row").count(), 1, "{printed}");
            assert!(printed.contains("Bruno"), "{printed}");
        }
    }

    #[test]
    fn transfers_file_to_a_path_refuses_a_file_that_is_not_the_size_the_export_reports() {
        let dir = folder();
        let path = dir.path().join("out.csv");
        let output = path.display().to_string();
        let fake = Fake::finished_export(Script {
            report: fake::export_report(json!({ "records": 2, "size_bytes": 3 })),
            file: FILE.to_vec(),
            ..Script::default()
        });
        let error = run(&fake, &["transfers", "file", fake::ID, "--output", &output]).unwrap_err();
        assert!(error.to_string().contains("bytes"), "{error}");
        assert!(!path.exists());
        let unwritable = dir
            .path()
            .join("none")
            .join("out.csv")
            .display()
            .to_string();
        let fake = Fake::finished_export(export_script(FILE));
        assert!(
            run(
                &fake,
                &["transfers", "file", fake::ID, "--output", &unwritable]
            )
            .is_err()
        );
        assert_eq!(fake.said("GET", "/file"), 0);
    }

    #[test]
    fn a_transfer_that_waits_in_the_queue_says_so_once() {
        let name = "a_transfer_that_waits_in_the_queue_says_so_once";
        let said = apart_with(name, &[(QUEUE_NOTICE, "200")], || {
            let fake = Fake::start(Script {
                queued: 6,
                ..export_script(FILE)
            });
            run(&fake, &["rows", "export", "it", "wines"]).unwrap();
        });
        if let Some((_, said)) = said {
            assert_eq!(
                said.matches("waits for another transfer").count(),
                1,
                "{said}"
            );
        }
    }

    #[test]
    fn a_transfer_that_does_not_queue_says_nothing_of_a_queue() {
        let name = "a_transfer_that_does_not_queue_says_nothing_of_a_queue";
        let said = apart_with(name, &[(QUEUE_NOTICE, "0")], || {
            let fake = export_fake(FILE);
            run(&fake, &["rows", "export", "it", "wines"]).unwrap();
        });
        if let Some((_, said)) = said {
            assert!(!said.contains("waits for another transfer"), "{said}");
        }
    }
}
