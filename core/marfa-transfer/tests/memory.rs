// What a read holds is counted, so these run apart from the other tests of the crate.
#[allow(dead_code, reason = "the crate's own tests use the rest")]
#[path = "../src/tests/workbook.rs"]
mod workbook;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use calamine::{Color, Sheet, Style};
use marfa_transfer::read::{Format, ReadOptions, read};
use marfa_transfer::{Import, Options, Refusal, Target};
use serde_json::json;
use workbook::package;

struct Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call goes to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let live = LIVE.fetch_add(layout.size(), Relaxed) + layout.size();
        PEAK.fetch_max(live, Relaxed);
        // SAFETY: the caller keeps the contract of `alloc`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        // SAFETY: the caller keeps the contract of `dealloc`.
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

const MIB: usize = 1 << 20;

// What a workbook may come to at the limits of an import: what opening it keeps, its cells with the values in their JSON, and its texts once each cell has its own.
const OPENED: usize = 512 * MIB;
const CELLS: usize = 5_000_000;
const TEXT: usize = 256 * MIB;

// The most that opening, reading and importing hold beside the file, where a cell has its share of its row and a text is both a value and the key of its record.
const fn most(opened: usize, cells: usize, in_json: usize, text: usize) -> usize {
    const CELL: usize = 95;
    const IN_JSON: usize = 157;
    // The reasons of the records that are listed, each with a reason for every column of a table.
    const REASONS: usize = 1000 * 64 * 250;
    let reading = opened + cells * CELL + text;
    let importing = cells * CELL + in_json * IN_JSON + 2 * text + REASONS;
    if reading > importing {
        reading
    } else {
        importing
    }
}

// The buffers calamine copies a tag or a text between, at its longest.
const BUFFERS: usize = 34 * MIB;
const _: () = assert!(most(OPENED, CELLS, 0, TEXT) + BUFFERS < 1300 * MIB);
const _: () = assert!(most(0, 0, CELLS, TEXT) < 1300 * MIB);

type Asked = (Target, Options);

fn new_table() -> Asked {
    let target = Target::NewTable {
        title: "Sums".into(),
    };
    (target, Options::default())
}

fn items(kind: &str) -> Asked {
    let fields = json!({ "note": { "type": kind } });
    let target = Target::Items {
        type_id: "test.note".into(),
        fields: fields.as_object().cloned().unwrap_or_default(),
    };
    let options = Options {
        name: "notes".into(),
        ..Options::default()
    };
    (target, options)
}

// The most that opening a workbook, reading it and making its import hold at once, beside the file.
fn held(file: &[u8], (target, options): Asked) -> (Result<usize, Refusal>, usize) {
    let before = LIVE.load(Relaxed);
    PEAK.store(before, Relaxed);
    let records = read(file, Format::Xlsx, &ReadOptions::default())
        .and_then(|sheet| Import::new(sheet, target, options))
        .map(|import| import.len());
    (records, PEAK.load(Relaxed) - before)
}

const ROOT: &str = r#"<Relationships><Relationship Type="x/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#;

// A workbook of one sheet, with the parts given in place of its own.
fn book(parts: &[(&str, String)]) -> Vec<u8> {
    let own = [
        ("_rels/.rels", ROOT),
        (
            "xl/workbook.xml",
            r#"<workbook><sheets><sheet name="S" id="a"/></sheets></workbook>"#,
        ),
        (
            "xl/_rels/workbook.xml.rels",
            r#"<Relationships><Relationship Id="a" Type="x/worksheet" Target="sheet.xml"/></Relationships>"#,
        ),
        (
            "xl/sheet.xml",
            r#"<worksheet><sheetData><row><c><v>1</v></c></row></sheetData></worksheet>"#,
        ),
    ];
    let given = parts
        .iter()
        .map(|(name, body)| (name.to_string(), body.clone()));
    let rest = own
        .iter()
        .filter(|(name, _)| !parts.iter().any(|(given, _)| given == name))
        .map(|(name, body)| (name.to_string(), body.to_string()));
    package(&given.chain(rest).collect::<Vec<_>>())
}

fn sheet_of(headers: &[&str], rows: impl Iterator<Item = String>) -> (&'static str, String) {
    let headers: String = headers
        .iter()
        .map(|header| format!(r#"<c t="str"><v>{header}</v></c>"#))
        .collect();
    let rows: String = rows.map(|cells| format!("<row>{cells}</row>")).collect();
    let xml = format!("<worksheet><sheetData><row>{headers}</row>{rows}</sheetData></worksheet>");
    ("xl/sheet.xml", xml)
}

fn shared(text: &str) -> (&'static str, String) {
    (
        "xl/sharedStrings.xml",
        format!("<sst><si><t>{text}</t></si></sst>"),
    )
}

fn too_big(answer: &Result<usize, Refusal>) -> bool {
    answer
        .as_ref()
        .is_err_and(|refusal| refusal.code() == "workbook_too_big")
}

#[test]
fn a_tag_calamine_reads_on_opening_keeps_no_more_than_it_is_counted_as() {
    // One past a power of two, where a list has just grown.
    const COUNT: usize = (1 << 16) + 1;
    let style = 3 * size_of::<(Style, u8)>() + 64;
    let of_style = 4 * (size_of::<(String, String)>() + 1);
    let sheet = 3 * size_of::<(Sheet, (String, String), String)>() + 2 * "xl/".len();
    let link = 4 * (size_of::<(String, (String, String))>() + 1);
    let styles = |open: &str, tag: &str, close: &str| {
        (
            "xl/styles.xml",
            format!(
                "<styleSheet>{open}{}{close}</styleSheet>",
                tag.repeat(COUNT)
            ),
        )
    };
    let formats: String = (0..COUNT)
        .map(|id| format!(r#"<numFmt numFmtId="{id}" formatCode="0"/>"#))
        .collect();
    let links: String = (0..COUNT)
        .map(|id| format!(r#"<Relationship Id="{id}"/>"#))
        .collect();
    for (tag, counted, part) in [
        ("xf", style, styles("<cellXfs>", "<xf/>", "</cellXfs>")),
        (
            "xf of a built-in format",
            style,
            styles("<cellXfs>", r#"<xf numFmtId="44"/>"#, "</cellXfs>"),
        ),
        ("font", of_style, styles("<fonts>", "<font/>", "</fonts>")),
        ("fill", of_style, styles("<fills>", "<fill/>", "</fills>")),
        (
            "border",
            of_style,
            styles("<borders>", "<border/>", "</borders>"),
        ),
        (
            "numFmt",
            of_style,
            (
                "xl/styles.xml",
                format!("<styleSheet><numFmts>{formats}</numFmts></styleSheet>"),
            ),
        ),
        (
            "si",
            3 * size_of::<String>() + 8,
            (
                "xl/sharedStrings.xml",
                format!("<sst>{}</sst>", "<si/>".repeat(COUNT)),
            ),
        ),
        (
            "si of rich text",
            3 * size_of::<String>() + 8 + 2,
            (
                "xl/sharedStrings.xml",
                format!("<sst>{}</sst>", "<si><r><t>a</t></r></si>".repeat(COUNT)),
            ),
        ),
        (
            "srgbClr",
            3 * size_of::<Color>(),
            (
                "xl/theme/theme1.xml",
                format!(
                    "<theme><clrScheme>{}</clrScheme></theme>",
                    r#"<dk1><srgbClr val="000000"/></dk1>"#.repeat(COUNT)
                ),
            ),
        ),
        (
            "sheet",
            sheet + 2 * "sheet.xml".len(),
            (
                "xl/workbook.xml",
                format!(
                    "<workbook>{}</workbook>",
                    r#"<sheet id="a"/>"#.repeat(COUNT)
                ),
            ),
        ),
        (
            "definedName",
            sheet,
            (
                "xl/workbook.xml",
                format!(
                    r#"<workbook><sheet name="S" id="a"/>{}</workbook>"#,
                    r#"<definedName name="n">A1</definedName>"#.repeat(COUNT)
                ),
            ),
        ),
        (
            "Relationship",
            link + "12345".len(),
            (
                "xl/_rels/workbook.xml.rels",
                format!(
                    r#"<Relationships><Relationship Id="a" Type="x/worksheet" Target="sheet.xml"/>{links}</Relationships>"#
                ),
            ),
        ),
    ] {
        let (_, held) = held(&book(&[part]), new_table());
        assert!(
            held <= COUNT * counted + MIB,
            "{tag}: {} bytes each, counted as {counted}",
            held / COUNT
        );
    }
}

#[test]
fn a_workbook_that_would_take_too_much_to_open_is_refused_before_it_is_opened() {
    let long = "0".repeat(MIB);
    let styled = |count: usize| {
        let style = r#"<xf numFmtId="200"/>"#.repeat(count);
        let format = format!(r#"<numFmt numFmtId="200" formatCode="{long}"/>"#);
        (
            "xl/styles.xml",
            format!(
                "<styleSheet><numFmts>{format}</numFmts><cellXfs>{style}</cellXfs></styleSheet>"
            ),
        )
    };
    let fonts = format!(
        r#"<styleSheet><fonts><font><name val="{long}"/></font></fonts><cellXfs>{}</cellXfs></styleSheet>"#,
        r#"<xf fontId="0"/>"#.repeat(600)
    );
    let sheets = |count: usize| {
        format!(
            "<workbook>{}</workbook>",
            r#"<sheet id="a"/>"#.repeat(count)
        )
    };
    let far = format!(
        r#"<Relationships><Relationship Id="a" Type="x/worksheet" Target="{long}"/></Relationships>"#
    );
    let bare = "<xf/>".repeat(1_100_000);

    let (few, _) = held(&book(&[styled(2)]), new_table());
    assert_eq!(few.ok(), Some(0));
    for (case, parts) in [
        (
            "styles",
            vec![(
                "xl/styles.xml",
                format!("<styleSheet><cellXfs>{bare}</cellXfs></styleSheet>"),
            )],
        ),
        ("a format in each style", vec![styled(600)]),
        ("a font in each style", vec![("xl/styles.xml", fonts)]),
        (
            "a path in each sheet",
            vec![
                ("xl/workbook.xml", sheets(300)),
                ("xl/_rels/workbook.xml.rels", far),
            ],
        ),
        // calamine reads `workbook.xml` where the relationship names a folder alone.
        (
            "a workbook named by its folder",
            vec![
                ("_rels/.rels", ROOT.replace("workbook.xml", "")),
                ("xl/workbook.xml", sheets(1_800_000)),
            ],
        ),
    ] {
        let (answer, held) = held(&book(&parts), new_table());
        assert!(too_big(&answer), "{case}: {answer:?}");
        assert!(held < 16 * MIB, "{case}: {held} bytes");
    }
}

#[test]
fn a_tag_or_a_text_of_any_length_is_refused_once_it_is_too_long() {
    let long = "a".repeat(3 * MIB);
    let half = "b".repeat(MIB + MIB / 2);
    let cell = |inside: &str| {
        (
            "xl/sheet.xml",
            format!(
                r#"<worksheet><sheetData><row><c t="inlineStr"><is>{inside}</is></c></row></sheetData></worksheet>"#
            ),
        )
    };
    let sheet = |xml: String| ("xl/sheet.xml", format!("<worksheet>{xml}</worksheet>"));

    let (fits, _) = held(&book(&[cell(&format!("<t>{half}</t>"))]), new_table());
    assert_eq!(fits.ok(), Some(0));
    for (case, part) in [
        ("a shared text", shared(&long)),
        (
            "a shared text in pieces",
            (
                "xl/sharedStrings.xml",
                format!("<sst><si><r><t>{half}</t></r><r><t>{half}</t></r></si></sst>"),
            ),
        ),
        ("a cell", cell(&format!("<t>{long}</t>"))),
        (
            "a cell in pieces",
            cell(&format!("<r><t>{half}</t></r><r><t>{half}</t></r>")),
        ),
        ("a tag", sheet(format!(r#"<sheetData x="{long}"/>"#))),
        (
            "a comment before the cells",
            sheet(format!("<!--{long}--><sheetData/>")),
        ),
        ("tags never closed", sheet("<a>".repeat(MIB))),
        (
            "tags never closed in the shared texts",
            (
                "xl/sharedStrings.xml",
                format!("<sst>{}", "<a>".repeat(MIB)),
            ),
        ),
    ] {
        let (answer, held) = held(&book(&[part]), new_table());
        assert!(too_big(&answer), "{case}: {answer:?}");
        assert!(held < 16 * MIB, "{case}: {held} bytes");
    }
}

fn check(case: &str, held: usize, most: usize) {
    let most = most + 2 * MIB;
    assert!(
        held < most,
        "{case}: {} MiB, over {} MiB",
        held / MIB,
        most / MIB
    );
}

#[test]
fn what_an_import_holds_grows_with_its_cells_whatever_they_hold() {
    const ROWS: usize = 6_000;
    const COLUMNS: usize = 50;
    const COVERED: usize = COLUMNS - 1;
    let names: Vec<String> = (0..COLUMNS).map(|at| format!("h{at}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let grid = |cell: &str| sheet_of(&names, (0..ROWS).map(|_| cell.repeat(COLUMNS)));
    let numbers = || {
        let (target, options) = new_table();
        let kinds = names.iter().map(|name| (name.to_string(), "number".into()));
        let options = Options {
            kinds: kinds.collect(),
            ..options
        };
        (target, options)
    };
    let array = |rest: &str| {
        let first = format!(
            r#"<c r="A2"><f t="array" ref="A2:AW{}">{}</f></c>"#,
            ROWS + 1,
            "A".repeat(200)
        );
        let rest = rest.repeat(COVERED);
        let rows = (0..ROWS).map(|row| {
            let own = if row == 0 { &first } else { &rest };
            format!(r#"{own}<c r="AX{}"><v>1</v></c>"#, row + 2)
        });
        sheet_of(&names, rows)
    };
    // An error or a formula is kept as text of its own, with 16 bytes beside a formula.
    for (case, sheet, asked, text) in [
        ("numbers", grid("<c><v>1</v></c>"), new_table(), 0),
        (
            "texts that do not fit",
            grid(r#"<c t="str"><v>ab</v></c>"#),
            numbers(),
            2,
        ),
        (
            "errors",
            grid(r#"<c t="e"><v>#N/A</v></c>"#),
            new_table(),
            14,
        ),
        ("formulas", grid("<c><f>1+1</f></c>"), new_table(), 16 + 3),
        (
            "an array formula over empty cells",
            array("<c/>"),
            new_table(),
            0,
        ),
        (
            "an array formula over cells left out",
            array(""),
            new_table(),
            0,
        ),
    ] {
        let (answer, held) = held(&book(&[sheet]), asked);
        assert_eq!(answer, Ok(ROWS), "{case}");
        let cells = ROWS * COLUMNS;
        check(case, held, most(0, cells, 0, cells * text));
    }
}

#[test]
fn what_an_import_holds_grows_with_its_texts_however_few_the_file_has() {
    let text = "t".repeat(32_000);
    let list =
        |item: &str, count: usize| format!("[{item}{}]", format!(",{item}").repeat(count - 1));
    let (zeros, too_many) = (list("0", 10_000), list("0", 16_000));
    let objects = list("{&quot;a&quot;:{&quot;a&quot;:1}}", 4_000);
    let tags = list("&quot;a&quot;", 16_000);
    let keyed = || {
        let (target, options) = new_table();
        let options = Options {
            key: Some("note".into()),
            ..options
        };
        (target, options)
    };
    for (case, text, rows, header, asked, in_json, kept) in [
        ("a value", &text, 1_000, "note", items("string"), 0, true),
        ("a value and a key", &text, 1_000, "note", keyed(), 0, true),
        ("lists", &zeros, 100, "note", items("array"), 10_001, true),
        (
            "objects",
            &objects,
            100,
            "note",
            items("array"),
            12_001,
            true,
        ),
        (
            "more values than an import takes",
            &too_many,
            400,
            "note",
            items("array"),
            CELLS / 400,
            false,
        ),
        (
            "more tags than an item takes",
            &tags,
            100,
            "tags",
            items("string"),
            0,
            true,
        ),
    ] {
        let cells = (0..rows).map(|row| format!(r#"<c><v>{row}</v></c><c t="s"><v>0</v></c>"#));
        let file = book(&[shared(text), sheet_of(&["number", header], cells)]);
        let (target, mut options) = asked;
        if matches!(target, Target::Items { .. }) {
            options.key = Some("number".into());
        }
        let (answer, held) = held(&file, (target, options));
        if kept {
            assert_eq!(answer, Ok(rows), "{case}");
        } else {
            assert_eq!(answer.unwrap_err().code(), "too_many_cells", "{case}");
        }
        check(
            case,
            held,
            most(0, 2 * rows, in_json * rows, rows * text.len()),
        );
    }
}

#[test]
fn a_record_too_large_to_send_is_let_go_as_it_is_read() {
    // One record of a text of 1 MiB in every column, which no row and no item holds.
    let names: Vec<String> = (0..60).map(|at| format!("h{at}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let row = r#"<c t="s"><v>0</v></c>"#.repeat(names.len());
    let file = book(&[
        shared(&"w".repeat(MIB)),
        sheet_of(&names, std::iter::once(row)),
    ]);
    let (answer, held) = held(&file, new_table());
    assert_eq!(answer, Ok(1));
    assert!(held < 80 * MIB, "{held} bytes");
}

#[test]
fn a_long_header_is_held_once_however_many_records_are_refused() {
    let header = "h".repeat(MIB);
    let rows = (0..200).map(|_| r#"<c t="e"><v>#N/A</v></c>"#.to_string());
    let (answer, held) = held(&book(&[sheet_of(&[&header], rows)]), new_table());
    assert_eq!(answer, Ok(200));
    assert!(held < 16 * MIB, "{held} bytes");
}
