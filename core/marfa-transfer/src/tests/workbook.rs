use std::io::{Cursor, Write};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

#[derive(Clone)]
pub enum X {
    Blank,
    T(&'static str),
    N(f64),
    D(f64),
    B(bool),
    E(&'static str),
    F(&'static str, Option<f64>),
    S(usize),
    Unaddressed(&'static str),
    // The cell's own XML, with `@` for its address.
    Raw(String),
}

fn address(row: usize, mut column: usize) -> String {
    let mut letters = Vec::new();
    loop {
        letters.insert(0, b'A' + (column % 26) as u8);
        if column < 26 {
            break;
        }
        column = column / 26 - 1;
    }
    format!("{}{}", String::from_utf8(letters).unwrap(), row + 1)
}

fn sheet_xml(rows: &[Vec<X>]) -> String {
    let mut out = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
    );
    for (r, row) in rows.iter().enumerate() {
        out += &format!(r#"<row r="{}">"#, r + 1);
        for (c, cell) in row.iter().enumerate() {
            let at = address(r, c);
            out += &match cell {
                X::Blank => String::new(),
                X::T(text) => format!(r#"<c r="{at}" t="inlineStr"><is><t>{text}</t></is></c>"#),
                X::N(n) => format!(r#"<c r="{at}"><v>{n}</v></c>"#),
                X::D(n) => format!(r#"<c r="{at}" s="1"><v>{n}</v></c>"#),
                X::B(b) => format!(r#"<c r="{at}" t="b"><v>{}</v></c>"#, u8::from(*b)),
                X::E(e) => format!(r#"<c r="{at}" t="e"><v>{e}</v></c>"#),
                X::F(f, Some(v)) => format!(r#"<c r="{at}"><f>{f}</f><v>{v}</v></c>"#),
                X::F(f, None) => format!(r#"<c r="{at}"><f>{f}</f></c>"#),
                X::S(index) => format!(r#"<c r="{at}" t="s"><v>{index}</v></c>"#),
                X::Unaddressed(text) => format!(r#"<c t="inlineStr"><is><t>{text}</t></is></c>"#),
                X::Raw(xml) => xml.replace('@', &at),
            };
        }
        out += "</row>";
    }
    out + "</sheetData></worksheet>"
}

pub fn workbook(sheets: &[(&str, Vec<Vec<X>>)], date1904: bool) -> Vec<u8> {
    workbook_sharing(sheets, date1904, &[])
}

pub fn workbook_sharing(
    sheets: &[(&str, Vec<Vec<X>>)],
    date1904: bool,
    shared: &[String],
) -> Vec<u8> {
    package(&parts_of(sheets, date1904, shared))
}

pub fn parts_of(
    sheets: &[(&str, Vec<Vec<X>>)],
    date1904: bool,
    shared: &[String],
) -> Vec<(String, String)> {
    let mut parts = Vec::new();
    let mut part = |name: &str, body: String| parts.push((name.to_string(), body));
    let overrides: String = (1..=sheets.len())
        .map(|n| format!(r#"<Override PartName="/xl/worksheets/sheet{n}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#))
        .collect();
    part(
        "[Content_Types].xml",
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/><Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/>{overrides}</Types>"#
        ),
    );
    part(
        "_rels/.rels",
        r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#.into(),
    );
    let names: String = sheets
        .iter()
        .enumerate()
        .map(|(n, (name, _))| {
            format!(
                r#"<sheet name="{name}" sheetId="{0}" r:id="rId{0}"/>"#,
                n + 1
            )
        })
        .collect();
    part(
        "xl/workbook.xml",
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><workbookPr date1904="{}"/><sheets>{names}</sheets></workbook>"#,
            u8::from(date1904)
        ),
    );
    let relations: String = (1..=sheets.len())
        .map(|n| format!(r#"<Relationship Id="rId{n}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet{n}.xml"/>"#))
        .collect();
    part(
        "xl/_rels/workbook.xml.rels",
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{relations}<Relationship Id="rId99" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/><Relationship Id="rId98" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="sharedStrings.xml"/></Relationships>"#
        ),
    );
    let strings: String = shared
        .iter()
        .map(|text| format!("<si><t>{text}</t></si>"))
        .collect();
    part(
        "xl/sharedStrings.xml",
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="{0}" uniqueCount="{0}">{strings}</sst>"#,
            shared.len()
        ),
    );
    part(
        "xl/styles.xml",
        r#"<?xml version="1.0" encoding="UTF-8"?><styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cellXfs count="2"><xf numFmtId="0"/><xf numFmtId="14" applyNumberFormat="1"/></cellXfs></styleSheet>"#.into(),
    );
    for (n, (_, rows)) in sheets.iter().enumerate() {
        part(
            &format!("xl/worksheets/sheet{}.xml", n + 1),
            sheet_xml(rows),
        );
    }
    parts
}

pub fn package(parts: &[(String, String)]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, body) in parts {
        zip.start_file(name.as_str(), options)
            .expect("a part starts");
        zip.write_all(body.as_bytes()).expect("a part writes");
    }
    zip.finish().expect("the zip finishes").into_inner()
}

// A zip of one part of zeros, which is small to store and large to open.
pub fn zeros(inflated: usize, parts: usize) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for n in 0..parts {
        zip.start_file(format!("part{n}.bin"), options)
            .expect("a part starts");
        zip.write_all(&vec![0; inflated / parts])
            .expect("a part writes");
    }
    zip.finish().expect("the zip finishes").into_inner()
}
