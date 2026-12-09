mod export;
mod import;
mod link;
mod reading;
mod run;
mod workbook;

use serde_json::{Map, Value, json};

use crate::read::{Format, ReadOptions, read};
use crate::stand_in as server;
use crate::import::Preview;
use crate::sheet::Sheet;
use crate::{Import, Machine, Options, Refusal, Target};
use server::{Counter, Server, drive};

pub const CELLAR: &str = "01900000-0000-7000-8000-00000000c0de";

pub fn csv(text: &str) -> Sheet {
    read(text.as_bytes(), Format::Csv, &ReadOptions::default()).expect("the fixture reads")
}

pub fn columns() -> Map<String, Value> {
    let Value::Object(columns) = json!({
        "name": { "type": "string", "label": "Name", "required": true, "max_length": 20 },
        "vintage": { "type": "integer", "label": "Vintage" },
        "price": { "type": "number", "label": "Price" },
        "opened": { "type": "date", "label": "Opened" },
        "note": { "type": "string", "label": "Note", "max_length": 100000 },
    }) else {
        unreachable!()
    };
    columns
}

pub fn cellar() -> Target {
    Target::Rows {
        item: CELLAR.into(),
        table: "wines".into(),
        columns: columns(),
    }
}

pub fn keyed(column: &str) -> Options {
    Options {
        name: "cellar".into(),
        key: Some(column.into()),
        ..Options::default()
    }
}

pub fn plan(text: &str, target: Target, options: Options) -> Result<Import, Refusal> {
    Import::new(csv(text), target, options)
}

pub fn rows_key() -> String {
    format!("{CELLAR}/wines")
}

/// What an import would do against a server, with nothing written.
pub fn preview(import: Import, server: &mut Server) -> Preview {
    let mut machine = Machine::with_ids(import, false, Box::new(Counter(0)));
    drive(&mut machine, server)
        .preview
        .expect("a preview is made")
}

/// Runs an import against a server with the ids it mints counted from `from`.
pub fn run(import: Import, server: &mut Server, from: u64) -> crate::Report {
    let mut machine = Machine::with_ids(import, true, Box::new(Counter(from)));
    drive(&mut machine, server)
}

/// Every place a record of the report is counted in.
pub fn total(report: &crate::Report) -> usize {
    report.created
        + report.updated
        + report.unchanged
        + report.refused.len()
        + report.changed_since_preview.len()
        + report.failed.len()
        + report.unsettled.len()
        + report.not_attempted
}
