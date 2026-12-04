use clap::Parser;
use marfa_transfer::read::Format;
use marfa_transfer::{
    Change, ColumnHint, ItemVersions, Mark, Method, MovedLink, Outcome, Position, Preview,
    Previewed, Reason, Rejected, RemovedLink, Report, Request, Sample, Undo,
};
use serde_json::json;

use super::args::{ExportFormat, export_format, path_piece};
use super::drive::call_of;
use super::show::{
    Plan, Undoing, counted, preview_json, preview_text, qualified, report_json, report_text,
};
use super::{Given, Place, Rerun, finishing, rerun_maps};
use crate::error::CliError;

fn parse(words: &[&str]) -> Result<crate::Cli, clap::Error> {
    let mut line = vec!["marfa"];
    line.extend_from_slice(words);
    crate::Cli::try_parse_from(line)
}

fn refused_as_usage(words: &[&str]) -> bool {
    parse(words).is_err_and(|error| error.exit_code() == 2)
}

#[test]
fn a_request_the_machine_names_keeps_its_query_body_and_idempotency_key() {
    let request = Request {
        method: Method::Post,
        path: "/items/01a1011e-87bd-7ab7-bbab-538453d75381/tables/wines/rows".into(),
        query: vec![("limit".into(), "5".into())],
        body: Some(json!({ "operations": [] })),
        idempotency_key: Some("key-1".into()),
        delay_secs: 0,
    };
    let call = call_of(&request);
    assert_eq!(
        call.segments,
        [
            "items",
            "01a1011e-87bd-7ab7-bbab-538453d75381",
            "tables",
            "wines",
            "rows"
        ]
    );
    assert_eq!(call.query, [("limit".to_string(), "5".to_string())]);
    assert!(
        call.headers
            .iter()
            .any(|(name, value)| name == "Idempotency-Key" && value == "key-1")
    );
    assert!(call.writes);
}

#[test]
fn a_read_asked_in_a_body_is_marked_as_changing_nothing() {
    let request = Request {
        method: Method::Post,
        path: "/items/bulk-get".into(),
        query: Vec::new(),
        body: Some(json!({ "ids": [] })),
        idempotency_key: None,
        delay_secs: 0,
    };
    assert!(!call_of(&request).writes);
    let get = Request {
        method: Method::Get,
        path: "/items".into(),
        query: Vec::new(),
        body: None,
        idempotency_key: None,
        delay_secs: 0,
    };
    assert!(!call_of(&get).writes);
}

#[test]
fn an_export_takes_its_format_from_the_flag_then_the_extension_then_csv() {
    let at = |name: &str| Some(std::path::PathBuf::from(name));
    assert_eq!(
        export_format(Some(ExportFormat::Tsv), at("a.csv").as_deref()).unwrap(),
        Format::Tsv
    );
    assert_eq!(
        export_format(None, at("a.JSONL").as_deref()).unwrap(),
        Format::JsonLines
    );
    assert_eq!(
        export_format(None, at("a.json").as_deref()).unwrap(),
        Format::Json
    );
    assert_eq!(
        export_format(None, at("a.dat").as_deref()).unwrap(),
        Format::Csv
    );
    assert_eq!(export_format(None, None).unwrap(), Format::Csv);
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

fn text(preview: &Preview) -> Vec<String> {
    let plan = Plan {
        routing: vec![("Name".into(), Some("name".into())), ("Notes".into(), None)],
        new_table: None,
        hints: Vec::new(),
        links: Vec::new(),
    };
    preview_text(preview, &plan, "rows")
}

fn previewed() -> Preview {
    Preview {
        records: vec![
            Previewed {
                position: Position::Line(2),
                key: None,
                links: Vec::new(),
                outcome: Outcome::New,
            },
            Previewed {
                position: Position::Line(3),
                key: Some("Rioja".into()),
                links: Vec::new(),
                outcome: Outcome::Changed(vec![Change {
                    field: "price".into(),
                    current: json!(12),
                    file: json!(14),
                }]),
            },
            Previewed {
                position: Position::Line(4),
                key: None,
                links: Vec::new(),
                outcome: Outcome::Unchanged,
            },
            Previewed {
                position: Position::Line(5),
                key: None,
                links: Vec::new(),
                outcome: Outcome::Refused(vec![Reason {
                    header: Some("Year".into()),
                    column: Some("year".into()),
                    message: "reads as a date two ways".into(),
                }]),
            },
        ],
        samples: Vec::new(),
    }
}

#[test]
fn the_preview_counts_each_kind_and_shows_a_change_as_marfa_holds_it_and_as_the_file_says_it() {
    let lines = text(&previewed());
    assert_eq!(
        lines[0],
        "4 rows read: 1 new, 1 changed, 1 already as the file says, 1 refused."
    );
    let all = lines.join("\n");
    assert!(all.contains("Notes left out"));
    assert!(all.contains("price: in Marfa 12, from file 14"));
    assert!(all.contains("line 5"));
    assert!(all.contains("column \"Year\" reads as a date two ways"));
}

#[test]
fn stored_text_with_control_characters_never_reaches_the_terminal_raw() {
    let preview = Preview {
        records: vec![Previewed {
            position: Position::Line(2),
            key: Some("a\u{1b}[31mb".into()),
            links: Vec::new(),
            outcome: Outcome::Changed(vec![Change {
                field: "name".into(),
                current: json!("x\u{1b}[2Jy"),
                file: json!("z"),
            }]),
        }],
        samples: vec![Sample {
            position: Position::Line(3),
            key: Some("k\u{1b}[1m".into()),
            values: serde_json::from_value(json!({ "na\u{1b}[2Jme": "v\u{1b}[31m" })).unwrap(),
        }],
    };
    assert!(!text(&preview).join("\n").contains('\u{1b}'));

    // A header a hint names is printed inside a command to copy: with a control
    // character in it, no command is offered, and nothing raw is printed.
    let plan = Plan {
        routing: Vec::new(),
        new_table: None,
        links: Vec::new(),
        hints: vec![
            ColumnHint {
                header: "Due\u{1b}[2J".into(),
                column: "due".into(),
                layouts: vec!["DD/MM/YYYY".into()],
            },
            ColumnHint {
                header: "Paid\u{202e}".into(),
                column: "paid".into(),
                layouts: vec!["DD/MM/YYYY".into(), "MM/DD/YYYY".into()],
            },
            ColumnHint {
                header: "Sent".into(),
                column: "sent".into(),
                layouts: vec!["DD/MM/YYYY".into()],
            },
        ],
    };
    let shown = preview_text(&Preview::default(), &plan, "rows").join("\n");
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
fn the_report_names_each_batch_to_undo_and_each_changed_items_versions() {
    let report = Report {
        created: 2,
        updated: 1,
        undo: Undo {
            row_batches: vec!["batch-1".into(), "batch-2".into()],
            created_items: vec!["item-a".into()],
            changed_items: vec![ItemVersions {
                id: "item-b".into(),
                before: Some(3),
                after: Some(4),
            }],
            added_links: vec!["edge-a".into()],
            moved_links: vec![MovedLink {
                edge: "edge-b".into(),
                from: "item-c".into(),
                to: "item-d".into(),
            }],
            removed_links: vec![RemovedLink {
                edge_type: "about".into(),
                item: "item-e".into(),
                to: "item-f".into(),
            }],
        },
        refused: vec![Rejected {
            position: Position::Row(9),
            reasons: Vec::new(),
        }],
        ..Report::default()
    };
    let rows = report_text(
        &report,
        "rows",
        &Undoing::Rows {
            item: "it".into(),
            table: "wines".into(),
        },
        None,
    )
    .join("\n");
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
    let items = report_text(
        &report,
        "items",
        &Undoing::Items {
            type_id: "user.book".into(),
            name: "books".into(),
        },
        None,
    )
    .join("\n");
    assert!(!items.contains("marfa rows undo"));
}

#[test]
fn the_json_report_says_whether_anything_was_sent() {
    let report = Report {
        not_attempted: 3,
        ..Report::default()
    };
    let saved = report_json(&report, true, None);
    let previewed = report_json(&report, false, None);
    assert_ne!(saved, previewed);
}

#[test]
fn a_long_list_of_created_items_names_the_source_bound_to_their_type() {
    let report = Report {
        undo: Undo {
            created_items: (0..60).map(|n| format!("item-{n}")).collect(),
            ..Undo::default()
        },
        ..Report::default()
    };
    let text = report_text(
        &report,
        "items",
        &Undoing::Items {
            type_id: "user.book".into(),
            name: "books".into(),
        },
        None,
    )
    .join("\n");
    assert!(
        text.contains("has the source import:user.book/books"),
        "{text}"
    );
}

fn new_records(count: u64) -> Preview {
    let value = |n: u64| json!(format!("value {n}"));
    Preview {
        records: (0..count)
            .map(|n| Previewed {
                position: Position::Line(n + 2),
                key: None,
                links: Vec::new(),
                outcome: Outcome::New,
            })
            .collect(),
        samples: (0..count.min(5))
            .map(|n| Sample {
                position: Position::Line(n + 2),
                key: (n == 0).then(|| "first".to_string()),
                values: (0..6)
                    .map(|column| (format!("c{column}"), value(n)))
                    .collect(),
            })
            .collect(),
    }
}

fn plan_with(hints: Vec<ColumnHint>) -> Plan {
    Plan {
        routing: vec![("Due date".into(), Some("due_date".into()))],
        new_table: None,
        hints,
        links: Vec::new(),
    }
}

#[test]
fn a_count_takes_the_singular_noun_at_one_and_the_plural_otherwise() {
    assert_eq!(counted(0, "rows"), "0 rows");
    assert_eq!(counted(1, "rows"), "1 row");
    assert_eq!(counted(2, "items"), "2 items");
    assert_eq!(qualified(1, "new", "items"), "1 new item");
    assert_eq!(qualified(3, "changed", "rows"), "3 changed rows");
    let one = Preview {
        records: new_records(1).records,
        samples: Vec::new(),
    };
    assert!(
        text(&one)[0].starts_with("1 row read: 1 new,"),
        "{:?}",
        text(&one)
    );
}

#[test]
fn a_date_column_proposed_as_text_says_how_to_make_it_a_date_column() {
    let one = ColumnHint {
        header: "Due date".into(),
        column: "due_date".into(),
        layouts: vec!["DD/MM/YYYY".into()],
    };
    let two = ColumnHint {
        header: "Seen".into(),
        column: "seen".into(),
        layouts: vec!["DD/MM/YYYY".into(), "MM/DD/YYYY".into()],
    };
    let lines = preview_text(
        &new_records(1),
        &plan_with(vec![one.clone(), two.clone()]),
        "rows",
    );
    let all = lines.join("\n");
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
    let document = preview_json(&new_records(1), &plan_with(vec![one, two]));
    assert_eq!(
        document["column_hints"],
        json!([
            { "header": "Due date", "column": "due_date", "date_layouts": ["DD/MM/YYYY"] },
            { "header": "Seen", "column": "seen", "date_layouts": ["DD/MM/YYYY", "MM/DD/YYYY"] },
        ])
    );
    let none = preview_text(&new_records(1), &plan_with(Vec::new()), "rows").join("\n");
    assert!(!none.contains("looks like dates"));
    assert_eq!(
        preview_json(&new_records(1), &plan_with(Vec::new()))["column_hints"],
        json!([])
    );
}

#[test]
fn the_preview_shows_up_to_five_new_records_with_their_values_and_says_how_many_more() {
    let few = preview_text(&new_records(2), &plan_with(Vec::new()), "rows");
    let all = few.join("\n");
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

    let many = preview_text(&new_records(8), &plan_with(Vec::new()), "rows").join("\n");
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

    let none = preview_text(&previewed(), &plan_with(Vec::new()), "rows").join("\n");
    assert!(!none.contains("To be added"), "{none}");

    let document = preview_json(&new_records(8), &plan_with(Vec::new()));
    let samples = document["samples"].as_array().unwrap();
    assert_eq!(samples.len(), 5);
    assert_eq!(samples[0]["position"], "line 2");
    assert_eq!(samples[0]["key"], "first");
    assert_eq!(samples[0]["values"]["c5"], "value 0");
}

#[test]
fn the_ids_of_what_an_import_made_are_listed_one_to_a_line_up_to_fifty() {
    let report = Report {
        undo: Undo {
            created_items: (0..60).map(|n| format!("item-{n}")).collect(),
            changed_items: (0..51)
                .map(|n| ItemVersions {
                    id: format!("changed-{n}"),
                    before: Some(1),
                    after: Some(2),
                })
                .collect(),
            row_batches: (0..51).map(|n| format!("batch-{n}")).collect(),
            ..Undo::default()
        },
        ..Report::default()
    };
    let items = report_text(
        &report,
        "items",
        &Undoing::Items {
            type_id: "user.book".into(),
            name: "books".into(),
        },
        None,
    );
    assert!(items.contains(&"  item-0".to_string()), "{items:?}");
    assert!(items.contains(&"  item-49".to_string()), "{items:?}");
    assert!(!items.contains(&"  item-50".to_string()), "{items:?}");
    assert!(items.iter().all(|line| !line.contains("item-0 item-1")));
    assert!(items.contains(&"  and 10 more; --json lists every id".to_string()));
    assert!(items.iter().any(|line| line.starts_with("  changed-49:")));
    assert!(!items.iter().any(|line| line.starts_with("  changed-50:")));
    assert!(items.contains(&"  and 1 more; --json lists every id".to_string()));
    let rows = report_text(
        &report,
        "rows",
        &Undoing::Rows {
            item: "it".into(),
            table: "wines".into(),
        },
        None,
    );
    assert!(rows.contains(&"  marfa rows undo it wines batch-49".to_string()));
    assert!(!rows.contains(&"  marfa rows undo it wines batch-50".to_string()));
    assert!(rows.contains(&"  and 1 more; --json lists every batch".to_string()));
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

fn stopped_after_saving() -> Report {
    Report {
        created: 3,
        not_attempted: 4,
        stopped: Some("Stopped by Ctrl-C.".into()),
        ..Report::default()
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

fn unkeyed() -> Rerun {
    Rerun::default()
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

    let lines = report_text(
        &stopped_after_saving(),
        "rows",
        &Undoing::Rows {
            item: "it".into(),
            table: "wines".into(),
        },
        Some(&finishing(&stopped_after_saving(), &rows_place(), &given, &keyed()).unwrap()),
    );
    let last = lines.last().unwrap();
    assert!(
        last.starts_with("  marfa rows import it wines books.csv"),
        "{lines:?}"
    );
    let document = report_json(
        &stopped_after_saving(),
        true,
        finishing(&stopped_after_saving(), &rows_place(), &given, &keyed()).as_ref(),
    );
    assert_eq!(
        document["finish"]["command"].as_str(),
        finishing(&stopped_after_saving(), &rows_place(), &given, &keyed())
            .unwrap()
            .command
            .as_deref()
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
    let finish = finishing(&stopped_after_saving(), &rows_place(), &given, &unkeyed()).unwrap();
    assert_eq!(finish.command, None);
    assert!(
        finish.note.contains("would add them again"),
        "{}",
        finish.note
    );
    assert!(finish.note.contains("--match-key"), "{}", finish.note);

    let made = Report {
        table: Some("table-1".into()),
        ..stopped_after_saving()
    };
    let finish = finishing(&made, &new_place(), &given, &unkeyed()).unwrap();
    assert_eq!(finish.command, None);
    assert!(
        finish.note.contains("marfa items trash table-1"),
        "{}",
        finish.note
    );

    // Nothing saved and no key: the same command is safe to run again.
    let unsent = Report {
        not_attempted: 2,
        stopped: Some("Stopped by Ctrl-C.".into()),
        ..Report::default()
    };
    let finish = finishing(&unsent, &rows_place(), &given, &unkeyed()).unwrap();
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
    let made = Report {
        table: Some("table-1".into()),
        ..stopped_after_saving()
    };
    let finish = finishing(&made, &new_place(), &given, &keyed()).unwrap();
    assert_eq!(
        finish.command.as_deref(),
        Some("marfa rows import table-1 table wine.csv --match-key Name")
    );
    // Known not made: the whole command is printed, so it can be run again.
    let unmade = Report {
        stopped: Some("Stopped by Ctrl-C.".into()),
        not_attempted: 5,
        ..Report::default()
    };
    let finish = finishing(&unmade, &new_place(), &given, &keyed()).unwrap();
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
        stopped: Some("No answer came when the table was made.".into()),
        not_attempted: 5,
        ..Report::default()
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
    let made = Report {
        table: Some("table-1".into()),
        ..stopped_after_saving()
    };
    let finish = finishing(&made, &new_place(), &given, &by_id).unwrap();
    assert_eq!(finish.command, None);
    assert!(
        finish.note.contains("commands above") && finish.note.contains("marfa items trash table-1"),
        "{}",
        finish.note
    );
    assert!(finish.note.contains("same command"), "{}", finish.note);

    let empty = Report {
        table: Some("table-1".into()),
        not_attempted: 3,
        stopped: Some("Stopped by Ctrl-C.".into()),
        ..Report::default()
    };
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
    let made = Report {
        table: Some("table-1".into()),
        ..stopped_after_saving()
    };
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
    let unmade = Report {
        stopped: Some("Stopped by Ctrl-C.".into()),
        not_attempted: 5,
        ..Report::default()
    };
    let finish = finishing(&unmade, &new_place(), &given, &rerun).unwrap();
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
    use marfa_transfer::read::{ReadOptions, read};
    use marfa_transfer::{Import, Options, Target};
    let sheet = |text: &str| read(text.as_bytes(), Format::Csv, &ReadOptions::default()).unwrap();
    let new_table = || Target::NewTable { title: "T".into() };
    let long = "x".repeat(120);

    // A header past 100 characters is cut in its label, so only its name
    // finds the column; a header that folds to another's name keeps its label.
    let import = Import::new(
        sheet(&format!("Name,Order date,{long},a b,A-B\n1,2,3,4,5\n")),
        new_table(),
        Options::default(),
    )
    .unwrap();
    let maps = rerun_maps(&import, &flags(&[]));
    let named: Vec<&str> = maps.iter().map(|(header, _)| header.as_str()).collect();
    assert_eq!(named, [long.as_str()], "{maps:?}");
    assert_eq!(maps[0].1.len(), 64);

    let import = Import::new(
        sheet("Name,Year\n1,2\n"),
        new_table(),
        Options {
            map: [("Name".to_string(), "wine_name".to_string())].into(),
            ..Options::default()
        },
    )
    .unwrap();
    assert_eq!(
        rerun_maps(&import, &flags(&["--map", "Name=wine_name"])),
        [("Name".to_string(), "wine_name".to_string())]
    );
}

#[test]
fn a_record_marfa_refused_or_left_unsettled_leaves_a_finishing_command_and_a_complete_run_none() {
    let args = flags(&["--match-key", "Name"]);
    let given = Given {
        links: &[],
        file: "wine.csv",
        flags: &args,
    };
    let mark = || Mark {
        position: Position::Line(2),
        key: Some("Alba".into()),
        note: "refused".into(),
    };
    let failed = Report {
        failed: vec![mark()],
        ..Report::default()
    };
    let unsettled = Report {
        unsettled: vec![mark()],
        ..Report::default()
    };
    for report in [&failed, &unsettled] {
        assert!(finishing(report, &rows_place(), &given, &keyed()).is_some());
    }
    let done = Report {
        created: 2,
        ..Report::default()
    };
    assert!(finishing(&done, &rows_place(), &given, &keyed()).is_none());
    let lines = report_text(
        &done,
        "rows",
        &Undoing::Rows {
            item: "it".into(),
            table: "wines".into(),
        },
        None,
    );
    assert!(!lines.iter().any(|line| line.contains("marfa rows import")));
    assert!(report_json(&done, true, None)["finish"].is_null());
}

mod preview_exit {
    use marfa_transfer::read::{Format, ReadOptions, read};
    use marfa_transfer::{Options, Target};
    use serde_json::json;

    use super::super::standing::{Stand, TABLE, TABLE_ITEM};
    use super::super::{Given, Place, import};
    use super::flags;
    use crate::error::Exit;
    use crate::output::Printer;
    use crate::remote::{Named, Remote};

    fn previewed_as(stand: &Stand, text: &str) -> Exit {
        let remote = Remote::resolve(&Named {
            url: Some(stand.url.clone()),
            key: Some("marfa_k1_example".into()),
            profile: None,
        })
        .expect("the stand-in resolves");
        let sheet = read(text.as_bytes(), Format::Csv, &ReadOptions::default()).unwrap();
        let columns = json!({
            "name": { "type": "string", "label": "Name", "required": true },
            "vintage": { "type": "integer", "label": "Vintage" },
        });
        let target = Target::Rows {
            item: TABLE_ITEM.into(),
            table: TABLE.into(),
            columns: columns.as_object().unwrap().clone(),
        };
        let options = Options {
            name: "cellar".into(),
            key: Some("name".into()),
            ..Options::default()
        };
        let args = flags(&["--preview"]);
        let given = Given {
            links: &[],
            file: "cellar.csv",
            flags: &args,
        };
        let place = Place::Rows {
            item: TABLE_ITEM.into(),
            table: TABLE.into(),
        };
        import(
            sheet,
            target,
            options,
            place,
            &given,
            &remote,
            &Printer { json: false },
        )
        .expect("the preview ends")
    }

    #[test]
    fn a_preview_exits_1_when_a_record_is_refused_and_0_when_none_is() {
        let stand = Stand::start();
        assert_eq!(
            previewed_as(&stand, "name,vintage\nAlba,2019\nBruno,not a year\n"),
            Exit::Refused
        );
        assert_eq!(
            previewed_as(&stand, "name,vintage\nAlba,2019\n"),
            Exit::Done
        );
        stand.with_server(|server| assert!(server.rows.is_empty()));
    }
}

mod driving {
    use marfa_transfer::read::{Format, ReadOptions, read};
    use marfa_transfer::{Import, Machine, Options, Target};
    use serde_json::json;

    use super::super::drive::{Ended, run};
    use super::super::standing::{Stand, TABLE, TABLE_ITEM};
    use crate::error::CliError;
    use crate::remote::{Named, Remote};

    fn remote(stand: &Stand) -> Remote {
        Remote::resolve(&Named {
            url: Some(stand.url.clone()),
            key: Some("marfa_k1_example".into()),
            profile: None,
        })
        .expect("the stand-in resolves")
    }

    fn machine(text: &str) -> Machine {
        let sheet = read(text.as_bytes(), Format::Csv, &ReadOptions::default()).unwrap();
        let columns = json!({
            "name": { "type": "string", "label": "Name", "required": true },
            "vintage": { "type": "integer", "label": "Vintage" },
        });
        let target = Target::Rows {
            item: TABLE_ITEM.into(),
            table: TABLE.into(),
            columns: columns.as_object().unwrap().clone(),
        };
        let options = Options {
            name: "cellar".into(),
            key: Some("name".into()),
            ..Options::default()
        };
        Machine::new(Import::new(sheet, target, options).unwrap(), false)
    }

    fn import(stand: &Stand, text: &str) -> Ended {
        let remote = remote(stand);
        let mut machine = machine(text);
        let first = machine.start();
        let Ended::Finished(_) = run(&mut machine, first, &remote, false, &mut |_| {}) else {
            panic!("the preview did not finish");
        };
        let step = machine.confirm();
        run(&mut machine, step, &remote, true, &mut |_| {})
    }

    #[test]
    fn a_write_the_key_is_refused_is_recorded_as_refused_and_ends_the_run_with_the_error() {
        for status in [401, 403] {
            let stand = Stand::start();
            stand.refuse_writes(status);
            let Ended::Failed(report, error) =
                import(&stand, "name,vintage\nAlba,2019\nBruno,2020\n")
            else {
                panic!("a {status} on a write did not end the run with an error");
            };
            assert!(
                matches!(&error, CliError::Refused { status: found, .. } if *found == status),
                "{error:?}"
            );
            assert_eq!(report.failed.len(), 2, "{status}: {:?}", report.failed);
            assert!(
                report.unsettled.is_empty(),
                "{status}: {:?}",
                report.unsettled
            );
            stand.with_server(|server| assert!(server.rows.is_empty()));
        }
    }
}

#[test]
fn a_sheet_for_a_text_file_and_an_encoding_for_a_workbook_are_usage_errors() {
    #[derive(clap::Parser)]
    struct Words {
        #[command(flatten)]
        args: super::args::ImportArgs,
    }
    let read = |flag: &str, value: &str, file: &str| {
        let words = Words::try_parse_from(["import", flag, value]).unwrap();
        words.args.sheet(std::path::Path::new(file))
    };
    for (flag, value, file) in [
        ("--sheet", "Sheet1", "wines.csv"),
        ("--sheet", "Sheet1", "wines.json"),
        ("--encoding", "windows-1252", "wines.xlsx"),
    ] {
        let error = read(flag, value, file).expect_err("the file is not there to read");
        assert!(
            matches!(&error, CliError::Usage(message) if message.contains(flag)),
            "{flag} for {file}: {error:?}"
        );
    }
    // The witness: the same flags with a file they fit get as far as reading it.
    for (flag, value, file) in [
        ("--sheet", "Sheet1", "wines.xlsx"),
        ("--encoding", "windows-1252", "wines.csv"),
    ] {
        let error = read(flag, value, file).expect_err("the file is not there to read");
        assert!(
            matches!(&error, CliError::Invalid(message) if message.contains("cannot read")),
            "{flag} for {file}: {error:?}"
        );
    }
}
