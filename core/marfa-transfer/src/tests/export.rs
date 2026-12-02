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
        out = out.with_byte_order_mark();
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
        ("Dune", 412, vec!["sf", "classic"]),
        ("Emma", 474, vec![]),
        ("Ubik", 0, vec!["sf"]),
    ]
    .into_iter()
    .enumerate()
    .map(|(n, (title, pages, tags))| Item {
        id: format!("01900000-0000-7000-8000-{:012x}", n + 1),
        type_id: "book".into(),
        source: None,
        source_id: None,
        properties: json!({ "title": title, "pages": pages })
            .as_object()
            .unwrap()
            .clone(),
        tags: tags.into_iter().map(String::from).collect(),
        version: 3,
    })
    .collect();
    for format in FORMATS {
        let mut out = Exporter::items(format, &fields).unwrap();
        let mut bytes = out.start().unwrap();
        for item in &held {
            bytes.extend(out.item(&item.id, &item.properties, &item.tags).unwrap());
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
