// What a read holds is counted, so these run apart from the other tests of the crate.
#[allow(dead_code, reason = "the crate's own tests use the rest")]
#[path = "../src/tests/workbook.rs"]
mod workbook;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use marfa_transfer::read::{Format, ReadOptions, read};
use marfa_transfer::{Import, Options, Refusal, Target};
use workbook::{X, package, workbook};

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

fn peak<T>(work: impl FnOnce() -> T) -> (T, usize) {
    let before = LIVE.load(Relaxed);
    PEAK.store(before, Relaxed);
    let made = work();
    (made, PEAK.load(Relaxed) - before)
}

#[test]
fn a_formula_many_cells_repeat_is_held_once() {
    let long = "A".repeat(MIB);
    let array = (
        format!(r#"<c r="@"><f t="array" ref="A2:CV2">{long}</f></c>"#),
        r#"<c r="@"/>"#,
    );
    let shared = (
        format!(r#"<c r="@"><f t="shared" ref="A2:CV2" si="0">{long}</f></c>"#),
        r#"<c r="@"><f t="shared" si="0"/></c>"#,
    );
    let names: Vec<X> = (0..100).map(|at| X::T(format!("h{at}").leak())).collect();
    for (first, rest) in [array, shared] {
        let mut row = vec![X::Raw(first)];
        row.resize(100, X::Raw(rest.into()));
        let bytes = workbook(&[("Sums", vec![names.clone(), row])], false);
        let (sheet, held) = peak(|| read(&bytes, Format::Xlsx, &ReadOptions::default()));
        assert!(sheet.is_ok());
        assert!(held < 8 * MIB, "{rest}: {held} bytes");
    }
}

#[test]
fn a_workbook_whose_opening_would_copy_one_text_past_the_limit_is_refused_unopened() {
    let long = "0".repeat(MIB);
    let book = |target: &str, sheets: usize, styles: String| {
        let parts = [
            ("_rels/.rels", r#"<Relationships><Relationship Type="x/relationships/officeDocument" Target="/XL/work&#98;ook.xml"/></Relationships>"#.to_string()),
            ("xl/workbook.xml", format!("<workbook><sheets>{}</sheets></workbook>", r#"<sheet name="S" id="a"/>"#.repeat(sheets))),
            ("XL/_rels/workbook.xml.rels", format!(r#"<Relationships><Relationship Id="a" Type="x/worksheet" Target="{target}"/></Relationships>"#)),
            ("xl/styles.xml", format!("<styleSheet>{styles}</styleSheet>")),
            ("xl/sheet.xml", r#"<worksheet><sheetData><row><c><v>1</v></c></row></sheetData></worksheet>"#.to_string()),
        ];
        package(&parts.map(|(name, body)| (name.to_string(), body)))
    };
    let formats = |count: usize| {
        let xfs = r#"<xf numFmtId="200"/>"#.repeat(count);
        format!(
            r#"<numFmts><numFmt numFmtId="200" formatCode="{long}"/></numFmts><cellXfs>{xfs}</cellXfs>"#
        )
    };
    let fonts = |count: usize| {
        let xfs = r#"<xf fontId="0"/>"#.repeat(count);
        format!(r#"<fonts><font><name val="{long}"/></font></fonts><cellXfs>{xfs}</cellXfs>"#)
    };
    let read = |bytes: &[u8]| read(bytes, Format::Xlsx, &ReadOptions::default());
    for few in [
        book("sheet.xml", 1, formats(2)),
        book("sheet.xml", 1, fonts(2)),
    ] {
        assert!(read(&few).is_ok());
    }
    for many in [
        book("sheet.xml", 1, formats(300)),
        book("sheet.xml", 1, fonts(300)),
        book(&long, 300, String::new()),
    ] {
        let (answer, held) = peak(|| read(&many));
        assert!(
            matches!(answer, Err(Refusal::WorkbookTooBig { .. })),
            "{answer:?}"
        );
        assert!(held < 8 * MIB, "{held} bytes");
    }
}

#[test]
fn a_long_header_is_held_once_however_many_records_are_refused() {
    let mut rows = vec![vec![X::T("h".repeat(MIB).leak())]];
    rows.resize(200, vec![X::E("#N/A")]);
    let bytes = workbook(&[("Sums", rows)], false);
    let sheet = read(&bytes, Format::Xlsx, &ReadOptions::default()).unwrap();
    let target = Target::NewTable {
        title: "Sums".into(),
    };
    let (import, held) = peak(|| Import::new(sheet, target, Options::default()));
    assert!(import.is_ok());
    assert!(held < 16 * MIB, "{held} bytes");
}
