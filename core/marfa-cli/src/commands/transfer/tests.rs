use clap::Parser;
use marfa_transfer::read::Format;
use marfa_transfer::{
    Change, ItemVersions, Method, Outcome, Position, Preview, Previewed, Reason, Rejected, Report,
    Request, Undo,
};
use serde_json::json;

use super::args::{ExportFormat, export_format, path_piece};
use super::drive::call_of;
use super::show::{Plan, Undoing, preview_text, report_json, report_text};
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
    for extra in [
        &["--match-key", "Name"][..],
        &["--match-id", "ID"][..],
        &["--preview", "--yes"][..],
    ] {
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
    };
    preview_text(preview, &plan, "rows")
}

fn previewed() -> Preview {
    Preview {
        records: vec![
            Previewed {
                position: Position::Line(2),
                key: None,
                outcome: Outcome::New,
            },
            Previewed {
                position: Position::Line(3),
                key: Some("Rioja".into()),
                outcome: Outcome::Changed(vec![Change {
                    field: "price".into(),
                    current: json!(12),
                    file: json!(14),
                }]),
            },
            Previewed {
                position: Position::Line(4),
                key: None,
                outcome: Outcome::Unchanged,
            },
            Previewed {
                position: Position::Line(5),
                key: None,
                outcome: Outcome::Refused(vec![Reason {
                    header: Some("Year".into()),
                    column: Some("year".into()),
                    message: "reads as a date two ways".into(),
                }]),
            },
        ],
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
            outcome: Outcome::Changed(vec![Change {
                field: "name".into(),
                current: json!("x\u{1b}[2Jy"),
                file: json!("z"),
            }]),
        }],
    };
    assert!(!text(&preview).join("\n").contains('\u{1b}'));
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
            unrecorded: 1,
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
    )
    .join("\n");
    assert!(rows.contains("Saved 2 new and 1 changed rows; 0 were already as the file says."));
    assert!(rows.contains("marfa rows undo it wines batch-1"));
    assert!(rows.contains("marfa rows undo it wines batch-2"));
    assert!(rows.contains("item-b: version 3 to 4"));
    assert!(rows.contains("item-a"));
    assert!(rows.contains("1 saved with an answer that was lost"));
    assert!(rows.contains("row 9"));
    let items = report_text(
        &report,
        "items",
        &Undoing::Items {
            type_id: "user.book".into(),
            name: "books".into(),
        },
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
    let saved = report_json(&report, true);
    let previewed = report_json(&report, false);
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
    )
    .join("\n");
    assert!(
        text.contains("has the source import:user.book/books"),
        "{text}"
    );
}
