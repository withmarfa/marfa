use serde_json::{Value, json};

use super::server::{Item, Row, Server};
use super::*;
use crate::Exporter;

const FORMATS: [Format; 4] = [Format::Csv, Format::Tsv, Format::Json, Format::JsonLines];

fn rows() -> Vec<Row> {
    [
        json!({ "name": "Rioja, \"Res\"\nGran", "vintage": 2019, "price": 12.5, "opened": "2024-05-01", "note": "a\ttab" }),
        json!({ "name": "Fino", "vintage": 9007199254740991_i64, "price": 8 }),
        json!({ "name": "Cava" }),
    ]
    .into_iter()
    .enumerate()
    .map(|(n, values)| Row {
        id: format!("01900000-0000-7000-8000-{:012x}", n + 1),
        values: values.as_object().unwrap().clone(),
    })
    .collect()
}

fn written(format: Format, rows: &[Row], bom: bool) -> Vec<u8> {
    let mut out = Exporter::rows(format, &columns()).unwrap();
    if bom {
        out = out.with_byte_order_mark().unwrap();
    }
    let mut bytes = out.start().unwrap();
    for row in rows {
        bytes.extend(out.row(&row.id, &row.values).unwrap());
    }
    bytes.extend(out.finish());
    bytes
}

#[test]
fn exported_rows_import_back_as_nothing_to_do() {
    for (format, bom) in FORMATS
        .map(|format| (format, false))
        .into_iter()
        .chain([(Format::Csv, true)])
    {
        let held = rows();
        let bytes = written(format, &held, bom);
        let sheet = read(&bytes, format, &ReadOptions::default()).unwrap();
        let mut server = Server::new();
        server.rows.insert(rows_key(), held);
        let import = Import::new(sheet, cellar(), Options::default()).unwrap();
        let counts = preview(import, &mut server).counts();
        assert_eq!(
            (counts.unchanged, counts.new, counts.changed, counts.refused),
            (3, 0, 0, 0),
            "{format:?} with a byte order mark: {bom}"
        );
    }
}

#[test]
fn an_edited_export_plans_only_the_edit() {
    let held = rows();
    let bytes = written(Format::Csv, &held, false);
    let edited = String::from_utf8(bytes).unwrap().replace(",8,", ",9,");
    let mut server = Server::new();
    server.rows.insert(rows_key(), held);
    let import = Import::new(csv(&edited), cellar(), Options::default()).unwrap();
    let counts = preview(import, &mut server).counts();
    assert_eq!((counts.changed, counts.unchanged), (1, 2));
}

#[test]
fn exported_items_import_back_as_nothing_to_do() {
    let Value::Object(fields) = json!({
        "title": { "type": "string", "label": "Title", "required": true },
        "pages": { "type": "integer", "label": "Pages" },
    }) else {
        unreachable!()
    };
    let held: Vec<Item> = [
        (
            "Dune",
            412,
            vec!["sf", "classic"],
            "2026-10-03T09:30:00.000Z",
        ),
        ("Emma", 474, vec![], "2024-02-29T23:59:59.999Z"),
        ("Ubik", 0, vec!["sf"], "1969-07-20T20:17:40.000Z"),
    ]
    .into_iter()
    .enumerate()
    .map(|(n, (title, pages, tags, at))| {
        Item::new(
            &format!("01900000-0000-7000-8000-{:012x}", n + 1),
            "book",
            None,
            None,
            json!({ "title": title, "pages": pages })
                .as_object()
                .unwrap()
                .clone(),
            tags.into_iter().map(String::from).collect(),
            3,
        )
        .occurring(at)
    })
    .collect();
    for format in FORMATS {
        let mut out = Exporter::items(format, &fields).unwrap();
        let mut bytes = out.start().unwrap();
        for item in &held {
            bytes.extend(
                out.item(&item.id, &item.properties, &item.tags, &item.occurred_at)
                    .unwrap(),
            );
        }
        bytes.extend(out.finish());
        let sheet = read(&bytes, format, &ReadOptions::default()).unwrap();
        let mut server = Server::new();
        server.items = held
            .iter()
            .map(|item| (item.id.clone(), item.clone()))
            .collect();
        let target = Target::Items {
            type_id: "book".into(),
            fields: fields.clone(),
        };
        let import = Import::new(
            sheet,
            target,
            Options {
                name: "shelf".into(),
                ..Options::default()
            },
        )
        .unwrap();
        let counts = preview(import, &mut server).counts();
        assert_eq!(
            (counts.unchanged, counts.new, counts.changed, counts.refused),
            (3, 0, 0, 0),
            "{format:?}"
        );
    }
}

#[test]
fn a_workbook_is_not_a_form_to_export() {
    assert!(Exporter::rows(Format::Xlsx, &columns()).is_err());
}

fn risky_columns() -> Map<String, Value> {
    let Value::Object(columns) = json!({
        "name": { "type": "string" },
        "delta": { "type": "integer" },
    }) else {
        unreachable!()
    };
    columns
}

fn risky_rows(exporter: &mut Exporter) -> Vec<u8> {
    let mut bytes = exporter.start().unwrap();
    for (n, name) in ["=1+1", "+1", "-x", "@a", "\tx", "\rx", "plain", "a=b"]
        .into_iter()
        .enumerate()
    {
        let values = json!({ "name": name, "delta": -5 });
        bytes.extend(
            exporter
                .row(
                    &format!("01900000-0000-7000-8000-{:012x}", n + 1),
                    values.as_object().unwrap(),
                )
                .unwrap(),
        );
    }
    bytes.extend(exporter.finish());
    bytes
}

#[test]
fn a_csv_ends_each_line_with_a_carriage_return_and_a_line_feed() {
    let bytes = written(Format::Csv, &rows(), false);
    let text = String::from_utf8(bytes).unwrap();
    assert!(text.starts_with("id,name,vintage,price,opened,note\r\n"));
    let bare = text.replace("\r\n", "").matches('\n').count();
    assert_eq!(bare, 1, "only the line feed inside a quoted value remains");
    let tsv = String::from_utf8(written(Format::Tsv, &rows(), false)).unwrap();
    assert!(tsv.starts_with("id\tname\tvintage\tprice\topened\tnote\n"));
}

#[test]
fn cells_a_spreadsheet_may_run_are_counted_and_guarded_on_request() {
    for format in FORMATS {
        let mut exporter = Exporter::rows(format, &risky_columns()).unwrap();
        risky_rows(&mut exporter);
        let counted = exporter.written();
        assert_eq!(
            (counted.records, counted.formula_cells, counted.guarded),
            (8, 6, 0),
            "{format:?}: a negative number and plain text are not counted"
        );
    }
    let mut guarded = Exporter::rows(Format::Csv, &risky_columns())
        .unwrap()
        .with_formula_guard()
        .unwrap();
    let text = String::from_utf8(risky_rows(&mut guarded)).unwrap();
    assert_eq!(guarded.written().guarded, 6);
    assert!(text.contains(",'=1+1,-5\r\n") && text.contains(",a=b,-5\r\n"));
    assert!(!text.contains(",=1+1,"));
    assert!(
        Exporter::rows(Format::Json, &risky_columns())
            .unwrap()
            .with_formula_guard()
            .is_err()
    );
}

#[test]
fn a_byte_order_mark_and_a_formula_guard_are_refused_alike_for_json() {
    for format in [Format::Json, Format::JsonLines] {
        let mark = Exporter::rows(format, &columns())
            .unwrap()
            .with_byte_order_mark()
            .err()
            .unwrap()
            .to_string();
        let guard = Exporter::rows(format, &columns())
            .unwrap()
            .with_formula_guard()
            .err()
            .unwrap()
            .to_string();
        assert!(
            mark.contains("byte order mark") && mark.contains("CSV and TSV"),
            "{mark}"
        );
        assert!(
            guard.contains("formula guard") && guard.contains("CSV and TSV"),
            "{guard}"
        );
    }
    for format in [Format::Csv, Format::Tsv] {
        assert!(
            Exporter::rows(format, &columns())
                .unwrap()
                .with_byte_order_mark()
                .is_ok()
        );
    }
}

fn book_fields() -> Map<String, Value> {
    let Value::Object(fields) = json!({
        "title": { "type": "string", "label": "Title" },
    }) else {
        unreachable!()
    };
    fields
}

fn one_book(format: Format) -> String {
    let mut out = Exporter::items(format, &book_fields()).unwrap();
    let mut bytes = out.start().unwrap();
    let properties = json!({ "title": "Dune" });
    bytes.extend(
        out.item(
            "01900000-0000-7000-8000-000000000001",
            properties.as_object().unwrap(),
            &["sf".to_string()],
            "2026-10-03T09:30:00.000Z",
        )
        .unwrap(),
    );
    bytes.extend(out.finish());
    String::from_utf8(bytes).unwrap()
}

#[test]
fn every_format_writes_an_items_own_time_after_its_tags_as_marfa_answers_it() {
    let csv = one_book(Format::Csv);
    assert_eq!(
        csv,
        "id,title,tags,occurred_at\r\n01900000-0000-7000-8000-000000000001,Dune,\"[\"\"sf\"\"]\",2026-10-03T09:30:00.000Z\r\n"
    );
    let tsv = one_book(Format::Tsv);
    assert!(tsv.starts_with("id\ttitle\ttags\toccurred_at\n"), "{tsv}");
    assert!(tsv.ends_with("\t2026-10-03T09:30:00.000Z\n"), "{tsv}");
    for format in [Format::Json, Format::JsonLines] {
        let text = one_book(format);
        assert!(
            text.contains("\"tags\":[\"sf\"],\"occurred_at\":\"2026-10-03T09:30:00.000Z\""),
            "{format:?}: {text}"
        );
    }
}

#[test]
fn a_field_named_occurred_at_cannot_be_exported_beside_the_items_own_time() {
    let Value::Object(fields) = json!({ "occurred_at": { "type": "datetime" } }) else {
        unreachable!()
    };
    let refused = Exporter::items(Format::Csv, &fields)
        .err()
        .expect("refused");
    assert!(refused.to_string().contains("\"occurred_at\""), "{refused}");
    let rows = Exporter::rows(Format::Csv, &fields);
    assert!(rows.is_ok(), "a table's column of that name has no clash");
}
