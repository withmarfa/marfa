use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use serde_json::json;

use super::workbook::{X, package, parts_of, workbook, workbook_sharing, zeros};
use crate::Refusal;
use crate::read::{Format, Limits, ReadOptions, read};
use crate::sheet::{Cell, DateSystem, Position, Sheet};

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
    assert!(crate::sheet::is_blank(&sheet.records[1].cells[1]));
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

    let latin = b"name\nCh\xE2teau\n";
    assert!(matches!(
        open(latin, Format::Csv),
        Err(Refusal::InvalidText { .. })
    ));
    let options = ReadOptions {
        encoding: Some("windows-1252".into()),
        ..ReadOptions::default()
    };
    let sheet = read(latin, Format::Csv, &options).unwrap();
    assert_eq!(sheet.records[0].cells[0], text("Château"));

    let unknown = ReadOptions {
        encoding: Some("klingon".into()),
        ..ReadOptions::default()
    };
    assert!(matches!(
        read(latin, Format::Csv, &unknown),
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
    assert!(crate::sheet::is_blank(&sheet.records[0].cells[1]));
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
        Cell::Json(Box::new(json!(["dry", "pale"])))
    );
    assert_eq!(
        sheet.records[0].cells[2],
        Cell::Json(Box::new(json!({"year": 1998})))
    );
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
fn a_json_list_is_refused_for_the_first_fault_that_a_whole_read_finds() {
    let named = |bytes: &[u8]| match open(bytes, Format::Json) {
        Err(Refusal::NotRecords(message)) => message,
        other => panic!("expected a refusal naming the records, got {other:?}"),
    };
    assert_eq!(named(b"[]"), "The list is empty.");
    assert_eq!(
        named(br#"[{"a":1},2,{"a":3},"x"]"#),
        "The record 2 is not an object."
    );

    for bytes in [
        &br#"[{"a":1},2,{"a":"#[..],
        br#"[{"a":1},2,{"a":3,"a":4}]"#,
        br#"[{"a":1}] trailing"#,
        br#"[{"a":1}"#,
    ] {
        assert!(
            matches!(open(bytes, Format::Json), Err(Refusal::Malformed(_))),
            "{}",
            String::from_utf8_lossy(bytes)
        );
    }
    assert!(matches!(
        open(br#"  {"a":1,"a":2}"#, Format::Json),
        Err(Refusal::Malformed(_))
    ));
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
fn a_letter_in_a_number_format_does_not_make_a_date() {
    for format in ["EUR #,##0.00", "0 kg", "G/通用格式"] {
        let mut parts = parts_of(
            &[("Budget", vec![vec![X::T("cost")], vec![X::D(1250.0)]])],
            false,
            &[],
        );
        let (_, styles) = parts
            .iter_mut()
            .find(|(name, _)| name == "xl/styles.xml")
            .unwrap();
        *styles = styles
            .replace(
                "<cellXfs",
                &format!(r#"<numFmts count="1"><numFmt numFmtId="164" formatCode="{format}"/></numFmts><cellXfs"#),
            )
            .replace(r#"numFmtId="14""#, r#"numFmtId="164""#);
        assert!(styles.contains(r#"xf numFmtId="164""#));
        let sheet = open(&package(&parts), Format::Xlsx).unwrap();
        assert_eq!(
            sheet.records[0].cells[0],
            Cell::Float(1250.0),
            "the format {format}"
        );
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
    assert!(matches!(&first[2], Cell::UnsavedFormula(f) if &**f == "B2/0"));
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

fn tight(cells: usize, inflated: u64) -> ReadOptions {
    ReadOptions {
        limits: Limits {
            max_cells: cells,
            max_inflated_bytes: inflated,
            ..Limits::default()
        },
        ..ReadOptions::default()
    }
}

#[test]
fn one_shared_string_used_by_many_cells_counts_every_time() {
    let big = "x".repeat(200 * 1024);
    let sheet = |uses: usize| {
        let mut rows = vec![vec![X::T("note")]];
        rows.extend((0..uses).map(|_| vec![X::S(0)]));
        workbook_sharing(&[("Cellar", rows)], false, std::slice::from_ref(&big))
    };
    let options = tight(1000, 1 << 20);
    assert!(read(&sheet(3), Format::Xlsx, &options).is_ok());
    assert!(matches!(
        read(&sheet(10), Format::Xlsx, &options),
        Err(Refusal::TooMuchText { .. })
    ));
}

#[test]
fn a_workbook_with_too_many_cells_is_refused() {
    let rows: Vec<Vec<X>> = (0..60).map(|_| vec![X::T("a"), X::T("b")]).collect();
    let bytes = workbook(&[("Cellar", rows)], false);
    assert!(read(&bytes, Format::Xlsx, &tight(1000, 1 << 20)).is_ok());
    assert!(matches!(
        read(&bytes, Format::Xlsx, &tight(100, 1 << 20)),
        Err(Refusal::TooManyCells { limit: 100 })
    ));
}

#[test]
fn a_workbook_row_is_not_padded_past_the_cell_budget() {
    // Sparse rows under a full header are each padded to the header's width.
    let names = [
        "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r",
        "s", "t", "u", "v", "w", "x", "y", "z",
    ];
    let mut rows: Vec<Vec<X>> = vec![names.iter().map(|name| X::T(name)).collect()];
    rows.extend((1..200).map(|_| {
        let mut row = vec![X::Blank; 26];
        row[0] = X::T("a");
        row[25] = X::T("b");
        row
    }));
    let bytes = workbook(&[("Cellar", rows)], false);
    assert!(read(&bytes, Format::Xlsx, &tight(6000, 1 << 20)).is_ok());
    let got = read(&bytes, Format::Xlsx, &tight(5000, 1 << 20));
    assert!(
        matches!(got, Err(Refusal::TooManyCells { .. })),
        "{:?}",
        got.map(|s| s.records.len())
    );
}

#[test]
fn a_file_of_only_commas_is_refused_by_cell_count() {
    let commas = format!("a\n{}\n", ",".repeat(10_000));
    assert!(matches!(
        read(commas.as_bytes(), Format::Csv, &tight(100, 1 << 20)),
        Err(Refusal::TooManyCells { limit: 100 })
    ));
    let tabs = format!("a\n{}\n", "\t".repeat(10_000));
    assert!(matches!(
        read(tabs.as_bytes(), Format::Tsv, &tight(100, 1 << 20)),
        Err(Refusal::TooManyCells { .. })
    ));
    let header = format!("{}\n", ",".repeat(10_000));
    assert!(matches!(
        read(header.as_bytes(), Format::Csv, &tight(100, 1 << 20)),
        Err(Refusal::TooManyCells { .. })
    ));
}

#[test]
fn json_with_a_different_key_in_each_object_is_refused_before_it_is_padded() {
    let objects: Vec<String> = (0..100).map(|n| format!("{{\"k{n}\":1}}")).collect();
    let array = format!("[{}]", objects.join(","));
    assert!(matches!(
        read(array.as_bytes(), Format::Json, &tight(1000, 1 << 20)),
        Err(Refusal::TooManyCells { .. })
    ));
    let lines = objects.join("\n");
    assert!(matches!(
        read(lines.as_bytes(), Format::JsonLines, &tight(1000, 1 << 20)),
        Err(Refusal::TooManyCells { .. })
    ));
}

#[test]
fn a_dense_workbook_and_the_same_csv_reach_the_cell_limit_at_the_same_size() {
    let rows: Vec<Vec<X>> = (0..100)
        .map(|_| vec![X::T("a"), X::T("b"), X::T("c")])
        .collect();
    let bytes = workbook(&[("Cellar", rows)], false);
    let csv: String = (0..100).map(|_| "a,b,c\n").collect();
    for (cells, fits) in [(300, true), (299, false)] {
        let options = tight(cells, 1 << 20);
        let book = read(&bytes, Format::Xlsx, &options);
        let text = read(csv.as_bytes(), Format::Csv, &options);
        assert_eq!(book.is_ok(), fits, "workbook at {cells}");
        assert_eq!(text.is_ok(), fits, "csv at {cells}");
    }
}

#[test]
fn a_file_with_more_columns_than_a_sheet_holds_is_refused_in_every_format() {
    use crate::read::MAX_HEADERS;
    let names: Vec<String> = (0..30_000).map(|n| format!("c{n}")).collect();
    let refused = |format: Format, bytes: &[u8]| {
        let started = std::time::Instant::now();
        let got = read(bytes, format, &ReadOptions::default());
        assert!(
            matches!(got, Err(Refusal::TooManyColumns { limit: MAX_HEADERS })),
            "{format:?}: {:?}",
            got.map(|sheet| sheet.headers.len())
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    };
    refused(Format::Csv, format!("{}\n", names.join(",")).as_bytes());
    refused(Format::Tsv, format!("{}\n", names.join("\t")).as_bytes());
    let objects: Vec<String> = names
        .iter()
        .map(|name| format!("{{\"{name}\":1}}"))
        .collect();
    refused(Format::Json, format!("[{}]", objects.join(",")).as_bytes());
    refused(Format::JsonLines, objects.join("\n").as_bytes());
    let mut row = vec![X::Blank; MAX_HEADERS];
    row.push(X::T("past XFD"));
    refused(Format::Xlsx, &workbook(&[("Wide", vec![row])], false));
    let rows = vec![
        vec![X::T("name")],
        vec![X::Unaddressed("c"); MAX_HEADERS + 1],
    ];
    refused(Format::Xlsx, &workbook(&[("Wide", rows)], false));

    let fit = &names[..MAX_HEADERS];
    let csv = read(
        format!("{}\n", fit.join(",")).as_bytes(),
        Format::Csv,
        &ReadOptions::default(),
    )
    .unwrap();
    assert_eq!(csv.headers.len(), MAX_HEADERS);
    let row = (0..MAX_HEADERS).map(X::S).collect();
    let wide = read(
        &workbook_sharing(&[("Wide", vec![row])], false, fit),
        Format::Xlsx,
        &ReadOptions::default(),
    )
    .unwrap();
    assert_eq!(wide.headers.len(), MAX_HEADERS);
}

fn raw(xml: &str) -> X {
    X::Raw(xml.into())
}

fn sheet_of(rows: Vec<Vec<X>>) -> Vec<u8> {
    workbook(&[("Sums", rows)], false)
}

fn unsaved(cell: &Cell) -> &str {
    match cell {
        Cell::UnsavedFormula(formula) => formula,
        other => panic!("not an unsaved formula: {other:?}"),
    }
}

#[test]
fn an_array_formula_with_saved_results_reads_as_its_results() {
    // As Excel writes them: a result in every cell of the range, an empty text among them.
    let sheet = open(
        &sheet_of(vec![
            vec![X::T("name"), X::T("double"), X::T("note")],
            vec![
                X::T("a"),
                raw(r#"<c r="@"><f t="array" ref="B2:B4">D2:D4*2</f><v>2</v></c>"#),
                raw(r#"<c r="@" t="str"><f t="array" ref="C2:C4">IF(D2:D4&gt;1,"big","")</f><v></v></c>"#),
            ],
            vec![
                X::T("b"),
                X::N(4.0),
                raw(r#"<c r="@" t="str"><v></v></c>"#),
            ],
            vec![X::T("c"), X::N(6.0), raw(r#"<c r="@" t="str"><v>big</v></c>"#)],
        ]),
        Format::Xlsx,
    )
    .unwrap();
    let column = |at: usize| -> Vec<Cell> {
        sheet
            .records
            .iter()
            .map(|record| record.cells[at].clone())
            .collect()
    };
    assert_eq!(column(1), [2.0, 4.0, 6.0].map(Cell::Float));
    assert_eq!(column(2), [Cell::Empty, Cell::Empty, text("big")]);
}

#[test]
fn every_cell_of_an_array_formula_with_no_saved_result_is_an_unsaved_formula() {
    let first = r#"<c r="@"><f t="array" ref="B2:C3">D2:E3*2</f><v/></c>"#;
    // The cells after the first are left out, as openpyxl writes them, or written empty.
    for rest in ["", r#"<c r="@"/>"#, r#"<c r="@" s="1"><v></v></c>"#] {
        let bytes = sheet_of(vec![
            vec![X::T("name"), X::T("one"), X::T("two")],
            vec![X::T("a"), raw(first), raw(rest)],
            vec![X::T("b"), raw(rest), raw(rest)],
            vec![X::T("c"), raw(rest), raw(rest)],
        ]);
        let sheet = open(&bytes, Format::Xlsx).unwrap();
        for record in &sheet.records[..2] {
            for cell in &record.cells[1..] {
                assert_eq!(unsaved(cell), "D2:E3*2", "{rest}");
            }
        }
        assert_eq!(sheet.records[2].cells[1..], [Cell::Empty, Cell::Empty]);
    }
}

#[test]
fn a_cell_with_no_result_inside_an_array_formula_that_has_one_is_an_unsaved_formula() {
    let bytes = sheet_of(vec![
        vec![X::T("name"), X::T("double")],
        vec![
            X::T("a"),
            raw(r#"<c r="@"><f t="array" ref="B2:B3">D2:D3*2</f><v>2</v></c>"#),
        ],
        vec![X::Blank, raw(r#"<c r="@"/>"#)],
    ]);
    let sheet = open(&bytes, Format::Xlsx).unwrap();
    assert_eq!(sheet.records[0].cells[1], Cell::Float(2.0));
    unsaved(&sheet.records[1].cells[1]);
}

#[test]
fn an_array_formula_whose_first_cell_alone_has_a_result_is_unsaved_in_the_others() {
    // As XlsxWriter writes it with `constant_memory`: a result in the first cell, and no other cell.
    let first = r#"<c r="@"><f t="array" ref="B2:C3">D2:E3*2</f><v>0</v></c>"#;
    let read = |second: X, below: X| {
        let bytes = sheet_of(vec![
            vec![X::T("name"), X::T("one"), X::T("two")],
            vec![X::T("a"), raw(first), second],
            vec![X::T("b"), below],
        ]);
        let sheet = open(&bytes, Format::Xlsx).unwrap();
        [
            &sheet.records[0].cells[2],
            &sheet.records[1].cells[1],
            &sheet.records[1].cells[2],
        ]
        .map(Clone::clone)
    };
    for cell in &read(X::Blank, X::Blank) {
        unsaved(cell);
    }
    // One more result, or an empty text for one, shows that the file saves them and leaves out blanks.
    assert_eq!(
        read(X::Blank, X::N(4.0)),
        [Cell::Empty, Cell::Float(4.0), Cell::Empty]
    );
    let [second, below, _] = read(raw(r#"<c r="@" t="str"><v></v></c>"#), X::Blank);
    assert_eq!([second, below], [Cell::Empty, Cell::Empty]);
}

#[test]
fn a_shared_formula_reads_as_its_results_or_as_each_cells_own_formula() {
    let rows = |result: &str| {
        sheet_of(vec![
            vec![X::T("name"), X::T("double")],
            vec![
                X::T("a"),
                raw(&format!(
                    r#"<c r="@"><f t="shared" ref="B2:B4" si="0">D2*2</f>{result}</c>"#
                )),
            ],
            vec![
                X::T("b"),
                raw(&format!(r#"<c r="@"><f t="shared" si="0"/>{result}</c>"#)),
            ],
            vec![X::T("c"), raw(r#"<c r="@"><f t="shared" si="7"/></c>"#)],
        ])
    };
    let saved = open(&rows("<v>8</v>"), Format::Xlsx).unwrap();
    assert_eq!(saved.records[0].cells[1], Cell::Float(8.0));
    assert_eq!(saved.records[1].cells[1], Cell::Float(8.0));
    let lost = open(&rows(""), Format::Xlsx).unwrap();
    assert_eq!(unsaved(&lost.records[0].cells[1]), "D2*2");
    assert_eq!(unsaved(&lost.records[1].cells[1]), "D3*2");
    unsaved(&lost.records[2].cells[1]);
}

#[test]
fn only_the_start_of_a_long_formula_is_kept_and_no_character_is_split() {
    let long = "é".repeat(5000);
    let bytes = sheet_of(vec![
        vec![X::T("sum")],
        vec![raw(&format!(r#"<c r="@"><f>{long}</f></c>"#))],
    ]);
    let sheet = open(&bytes, Format::Xlsx).unwrap();
    assert_eq!(
        unsaved(&sheet.records[0].cells[0]),
        format!("{}…", "é".repeat(200))
    );
}

#[test]
fn a_long_shared_formula_is_cut_before_a_reference_that_its_other_cells_would_move() {
    let shown = |tail: &str| {
        let long = format!("{}{tail}", "1+".repeat(98));
        let bytes = sheet_of(vec![
            vec![X::T("sum")],
            vec![raw(&format!(
                r#"<c r="@"><f t="shared" ref="A2:A3" si="0">{long}</f></c>"#
            ))],
            vec![raw(r#"<c r="@"><f t="shared" si="0"/></c>"#)],
        ]);
        let sheet = open(&bytes, Format::Xlsx).unwrap();
        let cell = unsaved(&sheet.records[1].cells[0]);
        cell.trim_start_matches("1+").to_string()
    };
    assert_eq!(shown("AB1234+1"), "…");
    assert_eq!(shown("LOG1(2)"), "…");
    assert_eq!(shown("A1+2+3"), "A2+2…");
}

#[test]
fn array_formulas_that_cover_too_many_cells_between_them_are_refused() {
    for result in ["", "<v>1</v>"] {
        let covering = |formulas: usize| {
            let first = format!(r#"<c r="@"><f t="array" ref="A2:A11">D2:D11</f>{result}</c>"#);
            let mut rows = vec![vec![X::T("sum")], vec![raw(&first.repeat(formulas))]];
            rows.extend((0..9).map(|_| vec![X::Blank, X::T("b")]));
            sheet_of(rows)
        };
        assert!(read(&covering(10), Format::Xlsx, &tight(100, 1 << 20)).is_ok());
        assert_eq!(
            read(&covering(11), Format::Xlsx, &tight(100, 1 << 20)).unwrap_err(),
            Refusal::TooManyArrayCells { limit: 100 },
            "{result}"
        );
    }
}

#[test]
fn a_workbook_whose_parts_are_not_where_calamine_reads_them_once_is_refused() {
    let root = r#"<Relationships><Relationship Type="x/relationships/officeDocument" Target="/XL/work&#98;ook.xml"/></Relationships>"#;
    let named = |target: &str| {
        let parts = [
            ("_rels/.rels", root.to_string()),
            (
                "xl/WORKBOOK.xml",
                r#"<workbook><sheets><sheet name="S" id="a"/></sheets></workbook>"#.to_string(),
            ),
            (
                "xl/_rels/workbook.xml.rels",
                format!(
                    r#"<Relationships><Relationship Id="a" Type="x/worksheet" Target="{target}"/></Relationships>"#
                ),
            ),
            (
                "xl/styles.xml",
                r#"<styleSheet><sheetData><row><c><v>1</v></c></row></sheetData></styleSheet>"#
                    .to_string(),
            ),
            (
                "xl/sheet.xml",
                r#"<worksheet><sheetData><row><c><v>1</v></c></row></sheetData></worksheet>"#
                    .to_string(),
            ),
        ];
        open(
            &package(&parts.map(|(name, body)| (name.to_string(), body))),
            Format::Xlsx,
        )
    };
    assert_eq!(named("sheet.xml").unwrap().headers, ["1"]);
    // A sheet in the part of the styles was counted as styles.
    assert_eq!(named("styles.xml").unwrap_err(), Refusal::ReaderFault);
    assert_eq!(named("none.xml").unwrap_err().code(), "malformed_file");
}

#[test]
fn many_array_formulas_over_many_blank_cells_read_in_time_that_grows_with_the_file() {
    let arrays = r#"<c r="@"><f t="array" ref="A2:A1048576">x</f><v>1</v></c>"#.repeat(40_000);
    let blanks = r#"<c r="B3"/>"#.repeat(200_000);
    let bytes = sheet_of(vec![
        vec![X::T("sum")],
        vec![raw(&arrays)],
        vec![raw(&blanks)],
    ]);
    let started = std::time::Instant::now();
    assert!(open(&bytes, Format::Xlsx).is_ok());
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
}

#[test]
fn a_read_told_to_stop_ends_before_the_end_of_the_file_in_every_format() {
    let book = sheet_of(vec![vec![X::T("a")], vec![X::T("b")]]);
    for (format, bytes) in [
        (Format::Csv, &b"a\nb\n"[..]),
        (Format::Tsv, b"a\nb\n"),
        (Format::Json, br#"[{"a":"b"}]"#),
        (Format::JsonLines, br#"{"a":"b"}"#),
        (Format::Xlsx, &book),
    ] {
        assert!(open(bytes, format).is_ok(), "{format:?}");
        let stopped = ReadOptions {
            stop: Arc::new(AtomicBool::new(true)),
            ..ReadOptions::default()
        };
        assert_eq!(
            read(bytes, format, &stopped).unwrap_err(),
            Refusal::Stopped,
            "{format:?}"
        );
    }
}

#[test]
fn the_values_of_a_json_text_are_counted_outside_its_strings() {
    use crate::read::values_in;
    for (text, values) in [
        ("1", 1),
        ("[1,2]", 3),
        (r#"{"a":[1,{"b":2}],"c":3}"#, 6),
        (r#"["a,b","c\",[d","e\\",1]"#, 5),
        ("[]", 1),
        ("{ }", 1),
        (r#"{"a":[],"b":[ ],"c":{},"d":[[],[]]}"#, 7),
    ] {
        assert_eq!(values_in(text.as_bytes()), values, "{text}");
    }
}

#[test]
fn a_text_is_measured_as_json_writes_it() {
    let text: String = (0..0x100).filter_map(char::from_u32).collect();
    let quotes = 2;
    assert_eq!(
        crate::sheet::written(&text) + quotes,
        serde_json::to_vec(&text).unwrap().len()
    );
}

#[test]
fn a_workbook_with_the_other_parts_excel_writes_reads_as_its_cells() {
    let mut parts = parts_of(
        &[(
            "Cellar",
            vec![
                vec![X::T("name"), X::T("opened")],
                vec![X::T("Rioja"), X::D(45000.0)],
            ],
        )],
        false,
        &[],
    );
    let relations = |links: &str| {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{links}</Relationships>"#
        )
    };
    let link = |id: usize, kind: &str, target: &str| {
        format!(
            r#"<Relationship Id="rId{id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}" Target="{target}"/>"#
        )
    };
    for (name, body) in &mut parts {
        let more = match name.as_str() {
            "_rels/.rels" => {
                link(2, "metadata/core-properties", "docProps/core.xml")
                    + &link(3, "extended-properties", "docProps/app.xml")
            }
            "xl/_rels/workbook.xml.rels" => {
                link(97, "theme", "theme/theme1.xml") + &link(96, "calcChain", "calcChain.xml")
            }
            _ => continue,
        };
        *body = body.replace("</Relationships>", &format!("{more}</Relationships>"));
    }
    parts.extend(
        [
            ("xl/theme/theme1.xml", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Office"><a:themeElements><a:clrScheme name="Office"><a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:srgbClr val="FFFFFF"/></a:lt1></a:clrScheme></a:themeElements></a:theme>"#.into()),
            ("docProps/core.xml", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:creator>A person</dc:creator></cp:coreProperties>"#.to_string()),
            ("docProps/app.xml", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties" xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes"><Application>Microsoft Excel</Application><TitlesOfParts><vt:vector size="1" baseType="lpstr"><vt:lpstr>Cellar</vt:lpstr></vt:vector></TitlesOfParts></Properties>"#.into()),
            ("xl/worksheets/_rels/sheet1.xml.rels", relations(&[
                link(1, "drawing", "../drawings/drawing1.xml"),
                link(2, "vmlDrawing", "../drawings/vmlDrawing1.vml"),
                link(3, "comments", "../comments1.xml"),
                link(4, "printerSettings", "../printerSettings/printerSettings1.bin"),
            ].concat())),
            ("xl/comments1.xml", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><comments xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><authors><author>A person</author></authors><commentList><comment ref="A2" authorId="0"><text><r><t>Not a cell</t></r></text></comment></commentList></comments>"#.into()),
            ("xl/drawings/vmlDrawing1.vml", r#"<xml xmlns:v="urn:schemas-microsoft-com:vml"><v:shape id="_x0000_s1025" type="_x0000_t202"/></xml>"#.into()),
            ("xl/drawings/drawing1.xml", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing"><xdr:twoCellAnchor/></xdr:wsDr>"#.into()),
            ("xl/drawings/_rels/drawing1.xml.rels", relations(&link(1, "image", "../media/image1.png"))),
            ("xl/media/image1.png", "\u{89}PNG".into()),
            ("xl/printerSettings/printerSettings1.bin", "\0\u{1}\u{2}".into()),
            ("xl/calcChain.xml", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><calcChain xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><c r="B2" i="1"/></calcChain>"#.into()),
        ]
        .map(|(name, body)| (name.to_string(), body)),
    );
    let sheet = open(&package(&parts), Format::Xlsx).unwrap();
    assert_eq!(sheet.headers, ["name", "opened"]);
    assert_eq!(sheet.records.len(), 1);
    assert_eq!(sheet.records[0].cells[0], text("Rioja"));
    assert!(matches!(sheet.records[0].cells[1], Cell::Date(_)));
}

// The cells of the first column below its header, of a sheet whose styles 1 on have these number formats.
fn with_formats(codes: &[&str], cells: &[&str]) -> Vec<Cell> {
    let mut rows = vec![vec![X::T("code"), X::T("beside")]];
    rows.extend(
        cells
            .iter()
            .map(|cell| vec![X::Raw((*cell).into()), X::Raw(r#"<c r="@" s="1"/>"#.into())]),
    );
    let mut parts = parts_of(&[("Codes", rows)], false, &[]);
    let ids = 164..164 + codes.len();
    let formats: String = ids
        .clone()
        .zip(codes)
        .map(|(id, code)| format!(r#"<numFmt numFmtId="{id}" formatCode="{code}"/>"#))
        .collect();
    let styles: String = ids.map(|id| format!(r#"<xf numFmtId="{id}"/>"#)).collect();
    let at = parts
        .iter()
        .position(|(name, _)| name == "xl/styles.xml")
        .unwrap();
    if codes.is_empty() {
        parts.remove(at);
    } else {
        parts[at].1 = format!(
            r#"<styleSheet><numFmts>{formats}</numFmts><cellXfs><xf numFmtId="0"/>{styles}</cellXfs></styleSheet>"#
        );
    }
    let sheet = open(&package(&parts), Format::Xlsx).unwrap();
    sheet
        .records
        .into_iter()
        .map(|mut record| record.cells.remove(0))
        .collect()
}

#[test]
fn a_number_keeps_the_format_that_shows_its_leading_zeros() {
    let zeros = |number| Cell::Formatted(number, "00000".into());
    let cells = with_formats(
        &["00000", "0.00"],
        &[
            r#"<c r="@" s="1"><v>2134</v></c>"#,
            r#"<c r="@"><v>2134</v></c>"#,
            r#"<c r="@" s="1"><v>94110</v></c>"#,
            r#"<c r="@" s="2"><v>2134</v></c>"#,
            r#"<c r="@" s="1"><f>2000+1</f><v>2001</v></c>"#,
            r#"<c r="@" s="1" t="str"><v>ab</v></c>"#,
            r#"<c r="@" s="9"><v>2134</v></c>"#,
            r#"<c r="@" s="x"><v>2134</v></c>"#,
            r#"<c r="@" s="1"><v>7</v></c>"#,
        ],
    );
    assert_eq!(
        cells,
        [
            zeros(2134.0),
            Cell::Float(2134.0),
            Cell::Float(94110.0),
            Cell::Float(2134.0),
            zeros(2001.0),
            text("ab"),
            Cell::Float(2134.0),
            Cell::Float(2134.0),
            zeros(7.0),
        ]
    );
    // The witness is the first cell above.
    let unstyled = with_formats(&[], &[r#"<c r="@" s="1"><v>2134</v></c>"#]);
    assert_eq!(unstyled, [Cell::Float(2134.0)]);
}
