// What a read holds is counted, so these run apart from the other tests of the crate.
#[allow(dead_code, reason = "the crate's own tests use the rest")]
#[path = "../src/tests/workbook.rs"]
mod workbook;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use calamine::{Color, Sheet, Style};
use marfa_transfer::read::{Format, ReadOptions, read};
use marfa_transfer::{
    Answer, Import, Link, MAX_KEPT_BYTES, Machine, Options, Refusal, Registry, Report, Request,
    Step, Target, link_specs, resolve_links,
};
use serde_json::{Map, Value, json};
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

// What a file may come to at the limits of an import: what opening a workbook keeps, its cells, and its texts once each cell has its own.
const OPENED: usize = 512 * MIB;
const CELLS: usize = 5_000_000;
const TEXT: usize = 256 * MIB;

// The reasons of the records that are listed, once where the file is read and once where Marfa's records are compared.
const REASONS: usize = 2 * 8 * MIB;

// A cell with its share of its row.
const CELL: usize = 95;

// The most that opening, reading and importing hold beside the file, where a cell has its share of its row and a text is both a value and the key of its record.
const fn most(opened: usize, cells: usize, in_json: usize, text: usize) -> usize {
    const IN_JSON: usize = 157;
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
const _: () = assert!(OPENED + CELLS * CELL + TEXT + BUFFERS < 1300 * MIB);
const _: () = assert!(MAX_KEPT_BYTES as usize + REASONS < 2100 * MIB);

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
fn held(file: &[u8], asked: Asked) -> (Result<usize, Refusal>, usize) {
    let (import, held) = imported(file, Format::Xlsx, asked);
    (import.map(|import| import.len()), held)
}

fn imported(
    file: &[u8],
    format: Format,
    (target, options): Asked,
) -> (Result<Import, Refusal>, usize) {
    peak(|| {
        read(file, format, &ReadOptions::default())
            .and_then(|sheet| Import::new(sheet, target, options))
    })
}

// What is made, and the most that making it holds.
fn peak<T>(make: impl FnOnce() -> T) -> (T, usize) {
    let before = LIVE.load(Relaxed);
    PEAK.store(before, Relaxed);
    let made = make();
    (made, PEAK.load(Relaxed) - before)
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

// calamine empties its buffer before nearly every event it reads. Each place that it reads on from is filled here with what holds no text, so one that a later version stops emptying fails.
#[test]
fn nothing_calamine_reads_past_is_gathered() {
    const FILLED: usize = 3 * MIB;
    let filler = "<!----><?a?>";
    let filler = filler.repeat(FILLED / filler.len());
    let part = |name: &'static str, xml: &str| (name, xml.replace('~', &filler));
    let strings = |xml: &str| part("xl/sharedStrings.xml", &format!("<sst>{xml}</sst>"));
    let styles = |xml: &str| part("xl/styles.xml", &format!("<styleSheet>{xml}</styleSheet>"));
    let sheet = |xml: &str| part("xl/sheet.xml", &format!("<worksheet>{xml}</worksheet>"));
    let cells = |xml: &str| sheet(&format!("<sheetData><row>{xml}</row></sheetData>"));
    let workbook = |xml: &str| {
        part(
            "xl/workbook.xml",
            &format!(r#"<workbook><sheets><sheet name="S" id="a"/></sheets>{xml}</workbook>"#),
        )
    };
    for (case, part, gathers) in [
        ("shared texts", strings("~<si/>"), false),
        ("a shared text", strings("<si>~<t>a</t></si>"), false),
        (
            "the text of a shared text",
            strings("<si><t>a~</t></si>"),
            true,
        ),
        (
            "a run of a shared text",
            strings("<si><r>~<t>a</t></r></si>"),
            false,
        ),
        (
            "the text of a run",
            strings("<si><r><t>~</t></r></si>"),
            true,
        ),
        (
            "a reading aid",
            strings("<si><rPh><t>~</t></rPh></si>"),
            true,
        ),
        (
            "a theme",
            part("xl/theme/theme1.xml", "<theme>~<clrScheme/></theme>"),
            false,
        ),
        (
            "a color of a theme",
            part(
                "xl/theme/theme1.xml",
                "<theme><clrScheme><dk1>~</dk1></clrScheme></theme>",
            ),
            false,
        ),
        ("styles", styles("~"), false),
        ("number formats", styles("<numFmts>~</numFmts>"), false),
        ("fonts", styles("<fonts>~</fonts>"), false),
        ("a font", styles("<fonts><font>~</font></fonts>"), false),
        ("fills", styles("<fills>~</fills>"), false),
        ("a fill", styles("<fills><fill>~</fill></fills>"), false),
        ("borders", styles("<borders>~</borders>"), false),
        (
            "a border",
            styles("<borders><border>~</border></borders>"),
            false,
        ),
        (
            "a side of a border",
            styles("<borders><border><left>~</left></border></borders>"),
            false,
        ),
        ("cell formats", styles("<cellXfs>~</cellXfs>"), false),
        (
            "a cell format",
            styles("<cellXfs><xf>~</xf></cellXfs>"),
            false,
        ),
        ("a workbook", workbook("~"), false),
        (
            "a name",
            workbook(r#"<definedName name="n">~</definedName>"#),
            true,
        ),
        (
            "the links of a workbook",
            part(
                "xl/_rels/workbook.xml.rels",
                r#"<Relationships>~<Relationship Id="a" Type="x/worksheet" Target="sheet.xml"/></Relationships>"#,
            ),
            false,
        ),
        (
            "the links of the file",
            part(
                "_rels/.rels",
                &ROOT.replace("<Relationships>", "<Relationships>~"),
            ),
            false,
        ),
        ("a sheet before its cells", sheet("~<sheetData/>"), false),
        ("a sheet's rows", sheet("<sheetData>~</sheetData>"), false),
        ("a row", cells("~<c><v>1</v></c>"), false),
        ("a cell", cells("<c>~<v>1</v></c>"), false),
        ("a number", cells("<c><v>1~</v></c>"), false),
        ("a text", cells(r#"<c t="str"><v>a~</v></c>"#), false),
        (
            "the value beside a text of its own",
            cells(r#"<c t="inlineStr"><v>~</v><is><t>a</t></is></c>"#),
            false,
        ),
        (
            "a text of its own",
            cells(r#"<c t="inlineStr"><is>~<t>a</t></is></c>"#),
            false,
        ),
        (
            "the text of a text of its own",
            cells(r#"<c t="inlineStr"><is><t>a~</t></is></c>"#),
            true,
        ),
        ("a formula", cells("<c><f>1~</f><v>1</v></c>"), false),
    ] {
        let (answer, held) = held(&book(&[part]), new_table());
        assert_eq!(too_big(&answer), gathers, "{case}: {answer:?}");
        assert!(held < FILLED, "{case}: {held} bytes");
    }
}

fn links(count: usize, of: &str) -> Vec<Link> {
    let types = [json!({ "id": "test.note" })];
    let edge_types = (0..count)
        .map(|at| json!({ "id": format!("e{at}"), "cardinality": "many-to-many" }))
        .collect();
    let specs: Vec<String> = (0..count)
        .map(|at| format!("{of}=e{at}:import:test.note/other"))
        .collect();
    resolve_links(
        &link_specs(&specs).unwrap(),
        "test.note",
        &Registry::new(&types, edge_types),
        &mut |_| Ok(Map::new()),
    )
    .unwrap()
}

#[test]
fn links_that_read_one_cell_share_its_text() {
    const ROWS: usize = 500;
    const LINKS: usize = 9;
    let text = "t".repeat(32_000);
    let cells = (0..ROWS).map(|row| format!(r#"<c><v>{row}</v></c><c t="s"><v>0</v></c>"#));
    let file = book(&[shared(&text), sheet_of(&["number", "name"], cells)]);
    let (target, options) = items("string");
    let options = Options {
        key: Some("number".into()),
        links: links(LINKS, "name"),
        ..options
    };
    let (answer, held) = held(&file, (target, options));
    assert_eq!(answer, Ok(ROWS));
    check("links", held, 2 * ROWS * text.len());
}

fn nothing(_: &Request) -> Value {
    json!([])
}

// What Marfa answers each read with.
type Marfa = dyn Fn(&Request) -> Value;

fn run(machine: &mut Machine, data: &Marfa) -> Report {
    let mut step = machine.start();
    loop {
        match step {
            Step::Done(report) => return *report,
            Step::Send(request) => {
                step = machine.feed(Answer::Reply {
                    status: 200,
                    body: json!({ "data": data(&request), "next_cursor": null }),
                    retry_after: None,
                    bytes: 0,
                });
            }
        }
    }
}

#[test]
fn an_import_counts_no_less_than_it_holds() {
    const ROWS: usize = 3_000;
    // Every item of the file as Marfa holds it, each with a note of its own and what is given beside it.
    fn holding(request: &Request, note: &Value, edges: &Value) -> Value {
        if request.path != "/items" {
            return json!([]);
        }
        let item = |row: usize| {
            json!({
                "id": format!("01900000-0000-7000-8000-{row:012x}"), "type": "test.note",
                "source_id": row.to_string(), "state": "active", "version": 1,
                "occurred_at": "2026-10-03T09:30:00.000Z",
                "properties": { "note": note, "other": note }, "edges": edges,
            })
        };
        (0..ROWS)
            .map(|row| json!({ "item": item(row), "metadata": { "tags": ["one", "two"] } }))
            .collect()
    }
    let list = |item: &str, count: usize| format!("[{}]", vec![item; count].join(","));
    let note = |value: String| move |row: usize| format!(r#"{{"id":"{row}","note":{value}}}"#);
    let (texts, wide) = ("t".repeat(300), "w".repeat(20));
    let edge = json!({
        "id": "01900000-0000-7000-8000-000000000001", "to_id": "01900000-0000-7000-8000-000000000002",
        "edge_type": "e0", "version": 1, "properties": { "import_source": "import:test.note/notes" },
    });
    let edges = json!({ "e0": { "data": vec![edge; 40], "next_cursor": null } });
    let held = |note: Value, edges: Value| -> Box<Marfa> {
        Box::new(move |request| holding(request, &note, &edges))
    };
    type Record = Box<dyn Fn(usize) -> String>;
    type Case<'a> = (&'a str, &'a str, Record, Vec<Link>, Box<Marfa>);
    let none = || -> Box<Marfa> { Box::new(nothing) };
    let cases: Vec<Case> = vec![
        (
            "numbers",
            "number",
            Box::new(note("1".into())),
            links(0, ""),
            none(),
        ),
        (
            "texts",
            "string",
            Box::new(note(format!("\"{texts}\""))),
            links(0, ""),
            none(),
        ),
        (
            "short texts",
            "string",
            Box::new(note("\"a\"".into())),
            links(0, ""),
            none(),
        ),
        (
            "numbers in a list",
            "array",
            Box::new(note(list("1", 60))),
            links(0, ""),
            none(),
        ),
        (
            "objects",
            "array",
            Box::new(note(list(r#"{"a":1}"#, 40))),
            links(0, ""),
            none(),
        ),
        (
            "objects of several fields",
            "array",
            Box::new(note(list(r#"{"a":1,"b":2,"c":3,"d":4,"e":5}"#, 9))),
            links(0, ""),
            none(),
        ),
        (
            "tags",
            "string",
            Box::new(|row| {
                let tags: Vec<String> = (0..30).map(|tag| format!("\"tag {tag}\"")).collect();
                format!(r#"{{"id":"{row}","note":"a","tags":[{}]}}"#, tags.join(","))
            }),
            links(0, ""),
            none(),
        ),
        (
            "keys",
            "string",
            Box::new({
                let texts = texts.clone();
                move |row| format!(r#"{{"id":"{row}{texts}","note":"a"}}"#)
            }),
            links(0, ""),
            none(),
        ),
        (
            "links",
            "string",
            Box::new(note(format!("\"{wide}\""))),
            links(5, "note"),
            none(),
        ),
        (
            "links of blanks",
            "string",
            Box::new(note("null".into())),
            links(5, "note"),
            none(),
        ),
        (
            "texts that Marfa holds",
            "string",
            Box::new(note("\"b\"".into())),
            links(0, ""),
            held(json!(texts), json!({})),
        ),
        (
            "objects that Marfa holds",
            "array",
            Box::new(note("[1]".into())),
            links(0, ""),
            held(json!(vec![json!({ "a": 1, "b": 2 }); 20]), json!({})),
        ),
        (
            "edges that Marfa holds",
            "string",
            Box::new(|row| format!(r#"{{"id":"{row}","note":"b","other":null}}"#)),
            links(1, "other"),
            held(json!("a"), edges),
        ),
    ];
    for (case, kind, record, links, marfa) in cases {
        let records: Vec<String> = (0..ROWS).map(record).collect();
        let file = format!("[{}]", records.join(","));
        let (target, options) = items(kind);
        let options = Options {
            key: Some("id".into()),
            links,
            map: [("note".to_string(), "note".to_string())].into(),
            ..options
        };
        let before = LIVE.load(Relaxed);
        let (import, _) = imported(file.as_bytes(), Format::Json, (target, options));
        let mut machine = Machine::new(import.unwrap(), false);
        let report = run(&mut machine, &*marfa);
        let held = LIVE.load(Relaxed) - before;
        let counted = machine.held() as usize;
        assert!(report.preview.is_some(), "{case}");
        assert!(
            held <= counted,
            "{case}: {held} bytes, counted as {counted}"
        );
    }
}

#[test]
fn a_file_at_the_cell_limit_has_room_to_be_imported_again_with_every_value_changed() {
    // The count grows with the records, so a part of them stands for all.
    const PART: usize = 50;
    const COLUMNS: usize = 50;
    const ROWS: usize = CELLS / COLUMNS / PART;
    let names: Vec<String> = (0..COLUMNS).map(|at| format!("column_{at}")).collect();
    // A text of 40 characters in every cell comes near the most text a file may hold.
    let text = |fill: &str| json!(fill.repeat(40));
    for (case, kind, file, marfa) in [
        ("numbers", "number", json!(1), json!(2)),
        ("texts", "string", text("a"), text("b")),
    ] {
        let of = |value: &Value| -> Map<String, Value> {
            let pair = |name: &String| (name.clone(), value.clone());
            names.iter().map(pair).collect()
        };
        let target = Target::Items {
            type_id: "test.note".into(),
            fields: of(&json!({ "type": kind })),
        };
        let options = Options {
            name: "notes".into(),
            key: Some("id".into()),
            ..Options::default()
        };
        let records: Vec<Value> = (0..ROWS)
            .map(|row| {
                let mut record = of(&file);
                record.insert("id".into(), json!(row.to_string()));
                Value::Object(record)
            })
            .collect();
        let bytes = serde_json::to_vec(&records).unwrap();
        let (import, _) = imported(&bytes, Format::Json, (target, options));
        let mut machine = Machine::new(import.unwrap(), false);
        let properties = of(&marfa);
        let held = move |_: &Request| -> Value {
            let item = |row: usize| json!({ "id": format!("item {row}"), "source_id": row.to_string(), "properties": properties });
            (0..ROWS).map(item).collect()
        };
        let report = run(&mut machine, &held);
        assert_eq!(report.stopped, None, "{case}");
        let whole = machine.held() * PART as u64;
        assert!(whole < MAX_KEPT_BYTES, "{case}: {} MiB", whole >> 20);
    }
}

#[test]
fn the_items_that_links_find_are_counted_as_they_are_held() {
    const ROWS: usize = 10_000;
    // Each name finds more items than are kept of it, in use and in the bin.
    fn several(request: &Request) -> Value {
        let keys = request
            .body
            .as_ref()
            .and_then(|body| body.get("source_ids"));
        keys.and_then(Value::as_array)
            .into_iter()
            .flatten()
            .flat_map(|key| {
                (0..12).map(move |at| {
                    json!({
                        "id": format!("01900000-0000-7000-8000-{at:012x}"),
                        "type": "test.note",
                        "state": if at % 2 == 0 { "active" } else { "trashed" },
                        "source_id": key,
                    })
                })
            })
            .collect()
    }
    let records: Vec<String> = (0..ROWS)
        .map(|row| format!(r#"{{"id":"{row}"}}"#))
        .collect();
    let file = format!("[{}]", records.join(","));
    let (target, options) = items("string");
    let options = Options {
        key: Some("id".into()),
        links: links(5, "id"),
        ..options
    };
    let before = LIVE.load(Relaxed);
    let (import, _) = imported(file.as_bytes(), Format::Json, (target, options));
    let mut machine = Machine::new(import.unwrap(), false);
    let report = run(&mut machine, &several);
    let held = LIVE.load(Relaxed) - before;
    let counted = machine.held() as usize;
    assert!(report.preview.is_some());
    assert!(held <= counted, "{held} bytes, counted as {counted}");
}

#[test]
fn a_json_file_is_counted_before_it_is_read_and_each_record_as_it_is() {
    let zeros = |count: usize| "0,".repeat(count - 1) + "0";
    let read_json = |text: &str, format| {
        peak(|| read(text.as_bytes(), format, &ReadOptions::default()).map(|_| ()))
    };
    let many = format!(r#"[{{"a":[{}]}}]"#, zeros(CELLS + 100_001));
    let (answer, held) = read_json(&many, Format::Json);
    assert_eq!(answer.unwrap_err().code(), "too_many_cells");
    assert!(held < MIB, "{held} bytes");
    let line = format!(r#"{{"a":[{}]}}"#, zeros(CELLS + 1));
    let (answer, held) = read_json(&line, Format::JsonLines);
    assert_eq!(answer.unwrap_err().code(), "too_many_cells");
    assert!(held < MIB, "{held} bytes");

    // A record that holds more than one may is read, and refused alone.
    let objects = vec![r#"{"a":1}"#; 2_400_000].join(",");
    let file = format!(r#"[{{"id":"1","note":[{objects}]}},{{"id":"2","note":[1]}}]"#);
    let (target, options) = items("array");
    let options = Options {
        key: Some("id".into()),
        ..options
    };
    let (import, held) = imported(file.as_bytes(), Format::Json, (target, options));
    let mut machine = Machine::new(import.unwrap(), false);
    let preview = run(&mut machine, &nothing).preview.unwrap();
    let shown = marfa_transfer::json::preview_json(
        &preview,
        &marfa_transfer::json::Plan {
            routing: Vec::new(),
            new_table: None,
            hints: Vec::new(),
            links: Vec::new(),
        },
    );
    assert_eq!(shown["counts"]["refused"], 1);
    assert_eq!(shown["counts"]["new"], 1);
    let reason = shown
        .pointer("/records/0/reasons/0")
        .and_then(Value::as_str);
    assert!(
        reason.unwrap().contains("at most 1000000 values"),
        "{reason:?}"
    );
    assert!(held < 850 * MIB, "{held} bytes");
}
