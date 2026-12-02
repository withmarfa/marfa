use serde_json::json;

use super::workbook::{X, workbook, zeros};
use crate::read::{Format, Limits, ReadOptions, read};
use crate::{Cell, DateSystem, Position, Refusal, Sheet};

fn open(bytes: &[u8], format: Format) -> Result<Sheet, Refusal> {
    read(bytes, format, &ReadOptions::default())
}

fn text(value: &str) -> Cell {
    Cell::Text(value.into())
}

#[test]
fn quoted_commas_and_line_breaks_stay_in_the_cell() {
    let sheet = open(
        b"name,note\r\n\"Rioja, Reserva\",\"two\nlines \"\"quoted\"\"\"\r\nTempranillo,\r\n",
        Format::Csv,
    )
    .unwrap();
    assert_eq!(sheet.headers, ["name", "note"]);
    assert_eq!(sheet.records[0].cells[0], text("Rioja, Reserva"));
    assert_eq!(sheet.records[0].cells[1], text("two\nlines \"quoted\""));
    assert_eq!(sheet.records[1].position, Position::Line(4));
    assert!(crate::is_blank(&sheet.records[1].cells[1]));
}

#[test]
fn a_bad_quote_is_refused_with_its_line() {
    let refused = open(b"a,b\n1,\"open\n", Format::Csv).unwrap_err();
    assert!(refused.to_string().contains("line 2"), "{refused}");
    assert!(open(b"a,b\n\"x\"y,2\n", Format::Csv).is_err());
}

#[test]
fn encodings_are_read_or_refused_never_guessed() {
    let marked = open(b"\xEF\xBB\xBFname\nCh\xC3\xA2teau\n", Format::Csv).unwrap();
    assert_eq!(marked.headers, ["name"]);
    assert_eq!(marked.records[0].cells[0], text("Château"));

    let mut wide = vec![0xFF, 0xFE];
    wide.extend("name\nRosé\n".encode_utf16().flat_map(u16::to_le_bytes));
    assert_eq!(
        open(&wide, Format::Csv).unwrap().records[0].cells[0],
        text("Rosé")
    );

    let legacy = b"name\nCh\xE2teau\n";
    assert!(matches!(
        open(legacy, Format::Csv),
        Err(Refusal::InvalidText { .. })
    ));
    let options = ReadOptions {
        encoding: Some("windows-1252".into()),
        ..ReadOptions::default()
    };
    let sheet = read(legacy, Format::Csv, &options).unwrap();
    assert_eq!(sheet.records[0].cells[0], text("Château"));

    let unknown = ReadOptions {
        encoding: Some("klingon".into()),
        ..ReadOptions::default()
    };
    assert!(matches!(
        read(legacy, Format::Csv, &unknown),
        Err(Refusal::UnknownEncoding(_))
    ));
}

#[test]
fn bad_headers_are_refused_whole() {
    assert!(matches!(open(b"", Format::Csv), Err(Refusal::NoHeader)));
    assert!(matches!(
        open(b"a,,c\n1,2,3\n", Format::Csv),
        Err(Refusal::EmptyHeader { column: 2 })
    ));
    let repeated = open(b"a,b,a\n1,2,3\n", Format::Csv).unwrap_err();
    assert!(matches!(
        repeated,
        Refusal::RepeatedHeader {
            first: 1,
            second: 3,
            ..
        }
    ));
}

#[test]
fn uneven_rows_are_padded_or_flagged() {
    let sheet = open(b"a,b\n1\n1,2,3\n", Format::Csv).unwrap();
    assert_eq!(sheet.records[0].cells[0], text("1"));
    assert!(crate::is_blank(&sheet.records[0].cells[1]));
    assert_eq!(sheet.records[0].overflow, 0);
    assert_eq!(sheet.records[1].overflow, 1);
}

#[test]
fn files_past_a_limit_are_refused_before_use() {
    let small = ReadOptions {
        limits: Limits {
            max_file_bytes: 12,
            max_records: 2,
            ..Limits::default()
        },
        ..ReadOptions::default()
    };
    assert!(matches!(
        read(b"a\n1\n2\n3\n4\n5\n6\n", Format::Csv, &small),
        Err(Refusal::FileTooLarge { .. })
    ));
    assert!(matches!(
        read(b"a\n1\n2\n3\n", Format::Csv, &small),
        Err(Refusal::TooManyRecords { limit: 2 })
    ));
}

#[test]
fn json_keeps_nested_values_and_first_seen_order() {
    let sheet = open(
        br#"[{"name":"Fino","tags":["dry","pale"],"cask":{"year":1998}},{"name":"Oloroso","size":3}]"#,
        Format::Json,
    )
    .unwrap();
    assert_eq!(sheet.headers, ["name", "tags", "cask", "size"]);
    assert_eq!(
        sheet.records[0].cells[1],
        Cell::Json(json!(["dry", "pale"]))
    );
    assert_eq!(sheet.records[0].cells[2], Cell::Json(json!({"year": 1998})));
    assert_eq!(sheet.records[1].cells[3], Cell::Integer(3));
    assert_eq!(sheet.records[1].cells[1], Cell::Empty);
    assert_eq!(sheet.records[1].position, Position::Record(2));

    assert!(matches!(
        open(b"{\"a\":1}", Format::Json),
        Err(Refusal::NotRecords(_))
    ));
    assert!(open(br#"[{"a":1,"a":2}]"#, Format::Json).is_err());
    assert!(open(br#"[[1,2]]"#, Format::Json).is_err());
}

#[test]
fn json_lines_read_one_object_a_line() {
    let sheet = open(b"{\"a\":1}\n\n{\"a\":2,\"b\":true}\n", Format::JsonLines).unwrap();
    assert_eq!(sheet.headers, ["a", "b"]);
    assert_eq!(sheet.records[1].position, Position::Line(3));
    assert_eq!(sheet.records[1].cells[1], Cell::Bool(true));
    let refused = open(b"{\"a\":1}\nnot json\n", Format::JsonLines).unwrap_err();
    assert!(refused.to_string().contains("line 2"), "{refused}");
}

#[test]
fn a_workbook_with_several_sheets_needs_one_named() {
    let bytes = workbook(
        &[
            ("Red", vec![vec![X::T("name")], vec![X::T("Rioja")]]),
            ("White", vec![vec![X::T("name")], vec![X::T("Albarino")]]),
        ],
        false,
    );
    let refused = open(&bytes, Format::Xlsx).unwrap_err();
    assert!(matches!(&refused, Refusal::SheetNeeded { names } if names.contains("White")));
    let options = ReadOptions {
        sheet: Some("White".into()),
        ..ReadOptions::default()
    };
    let sheet = read(&bytes, Format::Xlsx, &options).unwrap();
    assert_eq!(sheet.records[0].cells[0], text("Albarino"));
    let missing = ReadOptions {
        sheet: Some("Rose".into()),
        ..ReadOptions::default()
    };
    assert!(matches!(
        read(&bytes, Format::Xlsx, &missing),
        Err(Refusal::NoSuchSheet { .. })
    ));
}

#[test]
fn workbook_dates_carry_their_system() {
    for (date1904, system) in [(false, DateSystem::Year1900), (true, DateSystem::Year1904)] {
        let bytes = workbook(
            &[("Cellar", vec![vec![X::T("opened")], vec![X::D(45000.0)]])],
            date1904,
        );
        let sheet = open(&bytes, Format::Xlsx).unwrap();
        match &sheet.records[0].cells[0] {
            Cell::Date(serial) => {
                assert_eq!(serial.system, system);
                assert_eq!(serial.value, 45000.0);
            }
            other => panic!("not a date: {other:?}"),
        }
    }
}

#[test]
fn workbook_formulas_errors_and_blank_rows() {
    let bytes = workbook(
        &[(
            "Budget",
            vec![
                vec![X::T("item"), X::T("cost"), X::T("share"), X::T("flag")],
                vec![
                    X::T("Corks"),
                    X::F("1+1", Some(2.0)),
                    X::F("B2/0", None),
                    X::E("#DIV/0!"),
                ],
                vec![],
                vec![X::T("Foil"), X::N(3.5), X::Blank, X::B(true)],
            ],
        )],
        false,
    );
    let sheet = open(&bytes, Format::Xlsx).unwrap();
    let first = &sheet.records[0].cells;
    assert_eq!(first[1], Cell::Float(2.0));
    assert!(matches!(&first[2], Cell::UnsavedFormula(f) if f == "B2/0"));
    assert!(matches!(&first[3], Cell::Error(e) if e.contains("#DIV/0!")));
    assert_eq!(sheet.records[1].position, Position::Row(4));
    assert_eq!(sheet.records[1].cells[3], Cell::Bool(true));
}

#[test]
fn a_zip_that_inflates_past_the_budget_is_refused_unopened() {
    let options = ReadOptions {
        limits: Limits {
            max_inflated_bytes: 1 << 20,
            max_parts: 3,
            ..Limits::default()
        },
        ..ReadOptions::default()
    };
    let bomb = zeros(16 << 20, 1);
    assert!(bomb.len() < 64 * 1024, "the fixture is small to store");
    assert!(matches!(
        read(&bomb, Format::Xlsx, &options),
        Err(Refusal::WorkbookTooBig { .. })
    ));
    let within = read(&bomb, Format::Xlsx, &ReadOptions::default());
    assert!(!matches!(within, Err(Refusal::WorkbookTooBig { .. })));
    assert!(matches!(
        read(&zeros(100, 5), Format::Xlsx, &options),
        Err(Refusal::WorkbookTooManyParts { limit: 3 })
    ));
}
