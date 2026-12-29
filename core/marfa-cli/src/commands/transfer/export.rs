use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::args::{ExportOptions, ItemsExportArgs, RowsExportArgs, export_format, path_piece};
use super::download::{Sink, download};
use super::poll::{self, Sent};
use super::show::counted;
use crate::commands::filter_zone;
use crate::commands::views::items_zone;
use crate::error::CliError;
use crate::interrupt;
use crate::output::{Printer, printable};
use crate::remote::Remote;

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Written {
    format: String,
    records: u64,
    #[serde(rename = "type")]
    type_id: Option<String>,
    left_out: std::collections::BTreeMap<String, u64>,
    in_bin: u64,
    formula_cells: u64,
    guarded_cells: u64,
    undeclared_records: u64,
    undeclared_names: Vec<String>,
    withheld_records: u64,
}

struct Summary {
    noun: &'static str,
    from: String,
    output: Option<PathBuf>,
    written: Written,
    report: Value,
    guard: bool,
}

fn has(count: u64) -> &'static str {
    if count == 1 { "has" } else { "have" }
}

impl Summary {
    fn lines(&self) -> Vec<String> {
        let written = &self.written;
        let to = match &self.output {
            Some(path) => printable(&path.display().to_string()),
            None => "standard output".to_string(),
        };
        let mut lines = vec![format!(
            "Exported {} {} to {to} as {}.",
            counted(written.records as usize, self.noun),
            self.from,
            printable(&written.format)
        )];
        let cells = written.formula_cells;
        let one = written.guarded_cells == 1;
        if self.guard && written.guarded_cells > 0 {
            lines.push(format!(
                "{} that a spreadsheet would read as formulas {} an apostrophe before {}, so an import of this file keeps the apostrophe and does not read {} back unchanged.",
                counted(written.guarded_cells as usize, "text cells"),
                has(written.guarded_cells),
                if one { "it" } else { "them" },
                if one { "it" } else { "them" },
            ));
        } else if cells > 0 {
            let advice = if matches!(written.format.as_str(), "csv" | "tsv") {
                if cells == 1 {
                    "--guard-formulas puts an apostrophe before it."
                } else {
                    "--guard-formulas puts an apostrophe before them."
                }
            } else {
                "JSON is written as it is."
            };
            lines.push(format!(
                "{} {} with =, +, -, @, a tab or a carriage return, which a spreadsheet may run as a formula when it opens the file. {advice}",
                counted(cells as usize, "text cells"),
                if cells == 1 { "starts" } else { "start" }
            ));
        }
        let withheld = written.withheld_records;
        if withheld > 0 {
            lines.push(format!(
                "{} {} an item this credential cannot read in an item column, so {} empty.",
                counted(withheld as usize, "rows"),
                if withheld == 1 { "names" } else { "name" },
                if withheld == 1 {
                    "that cell is"
                } else {
                    "those cells are"
                },
            ));
        }
        if !written.left_out.is_empty() {
            let left: Vec<String> = written
                .left_out
                .iter()
                .map(|(name, count)| format!("{} ({count})", printable(name)))
                .collect();
            lines.push(format!(
                "Items of other types were left out: {}.",
                left.join(", ")
            ));
        }
        let undeclared = written.undeclared_records;
        if undeclared > 0 {
            let names: Vec<String> = written
                .undeclared_names
                .iter()
                .map(|name| printable(name))
                .collect();
            let (what, holder) = if self.noun == "rows" {
                ("values for columns the table does not declare", "rows")
            } else {
                ("properties their type does not declare", "items")
            };
            lines.push(format!(
                "{} {} {what} ({}); {} not in the file.",
                counted(undeclared as usize, holder),
                if undeclared == 1 { "holds" } else { "hold" },
                names.join(", "),
                if undeclared == 1 { "it is" } else { "they are" }
            ));
        }
        if written.in_bin > 0 {
            lines.push(format!(
                "{} in the bin {} left out.",
                counted(written.in_bin as usize, "items"),
                if written.in_bin == 1 { "was" } else { "were" }
            ));
        }
        lines
    }

    fn json(&self) -> Value {
        let mut value = self.report.clone();
        if let Some(fields) = value.as_object_mut() {
            fields.insert(
                "output".into(),
                json!(self.output.as_ref().map(|path| path.display().to_string())),
            );
        }
        value
    }

    /// With `--output`, the report is the command's output; without it the
    /// file is, and the report goes to standard error.
    fn say(&self, out: &Printer) -> Result<(), CliError> {
        match (&self.output, out.json) {
            (Some(_), true) => out.value(&self.json()),
            (Some(_), false) => {
                for line in self.lines() {
                    out.line(&line)?;
                }
                Ok(())
            }
            (None, true) => {
                writeln!(
                    crate::output::stderr_json(),
                    "{}",
                    serde_json::to_string_pretty(&self.json())?
                )?;
                Ok(())
            }
            (None, false) => {
                for line in self.lines() {
                    crate::errln!("{line}");
                }
                Ok(())
            }
        }
    }
}

const STOPPED: &str = "Stopped by Ctrl-C. Nothing was written.";

fn stopped() -> Result<Option<Value>, CliError> {
    crate::errln!("{STOPPED}");
    interrupt::ended_by_interrupt();
    Ok(None)
}

/// Runs the export on the server and answers its report once the file is where it was asked for, or `None` after a Ctrl-C.
fn exported(
    remote: &Remote,
    export: Map<String, Value>,
    output: Option<&Path>,
) -> Result<Option<Value>, CliError> {
    interrupt::stop_on_interrupt();
    let mut sink = Sink::open(output)?;
    let transfer = poll::start(remote, json!({ "export": export }))?;
    let id = poll::id(&transfer).to_string();
    let transfer = match poll::follow(remote, &id, |_| false, |_| {}) {
        Ok(Sent::Answered(transfer)) => transfer,
        Ok(Sent::Stopped) => {
            poll::stop(remote, &id, "export")?;
            return stopped();
        }
        Err(error) => {
            poll::cancel_once_or_name(remote, &id, "export");
            return Err(error);
        }
    };
    let size = super::exportable(&transfer)?;
    let report = transfer.get("report").cloned().unwrap_or(Value::Null);
    if download(remote, &id, size, &mut sink)?.is_none() {
        poll::file_not_written(&id);
        return stopped();
    }
    sink.publish()
        .inspect_err(|_| poll::file_not_written(&id))?;
    Ok(Some(report))
}

fn written(report: &Value) -> Written {
    serde_json::from_value(report.clone()).unwrap_or_default()
}

pub fn rows_export(args: RowsExportArgs, remote: &Remote, out: &Printer) -> Result<(), CliError> {
    path_piece(&args.item, "the item id")?;
    path_piece(&args.table, "the table name")?;
    let ExportOptions {
        format,
        output,
        guard_formulas,
    } = args.options;
    let mut export = Map::new();
    export.insert(
        "format".into(),
        json!(export_format(format, output.as_deref())),
    );
    export.insert("item".into(), json!(args.item));
    export.insert("table".into(), json!(args.table));
    if guard_formulas {
        export.insert("guard_formulas".into(), json!(true));
    }
    let Some(report) = exported(remote, export, output.as_deref())? else {
        return Ok(());
    };
    Summary {
        noun: "rows",
        from: format!("of the table \"{}\"", printable(&args.table)),
        output,
        written: written(&report),
        report,
        guard: guard_formulas,
    }
    .say(out)
}

pub fn items_export(args: ItemsExportArgs, remote: &Remote, out: &Printer) -> Result<(), CliError> {
    let ExportOptions {
        format,
        output,
        guard_formulas,
    } = args.options;
    if let Some(view) = &args.view {
        path_piece(view, "the view id")?;
    }
    let asked = args.time_zone.as_deref();
    let zone = match &args.view {
        Some(view) => items_zone(view, asked, remote)?,
        None => filter_zone(asked, args.filter.as_deref())?,
    };
    let mut export = Map::new();
    export.insert(
        "format".into(),
        json!(export_format(format, output.as_deref())),
    );
    let mut put = |name: &str, value: &Option<String>| {
        if let Some(value) = value {
            export.insert(name.into(), json!(value));
        }
    };
    put("type", &args.type_id);
    put("filter", &args.filter);
    put("time_zone", &zone);
    put("view", &args.view);
    if guard_formulas {
        export.insert("guard_formulas".into(), json!(true));
    }
    let Some(report) = exported(remote, export, output.as_deref())? else {
        return Ok(());
    };
    let written = written(&report);
    Summary {
        noun: "items",
        from: format!(
            "of type {}",
            printable(written.type_id.as_deref().unwrap_or_default())
        ),
        output,
        written,
        report,
        guard: guard_formulas,
    }
    .say(out)
}
