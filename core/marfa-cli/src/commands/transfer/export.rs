use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::super::transfers::file_request;
use super::args::{ExportOptions, ItemsExportArgs, RowsExportArgs, export_format, path_piece};
use super::poll::{self, Sent};
use super::show::counted;
use crate::commands::owner_file::Partial;
use crate::error::CliError;
use crate::interrupt;
use crate::output::{Printer, printable};
use crate::remote::Remote;

const CHUNK: usize = 64 * 1024;

enum Sink {
    Beside(Partial),
    Anonymous(File),
}

impl Sink {
    fn open(output: Option<&Path>) -> Result<Sink, CliError> {
        if let Some(path) = output {
            return Ok(Sink::Beside(Partial::beside(path)?));
        }
        let cannot = |error: std::io::Error| {
            CliError::Invalid(format!("cannot make a file to hold the export: {error}"))
        };
        let mut attempt = 0u32;
        loop {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.subsec_nanos());
            let path = std::env::temp_dir().join(format!(
                "marfa-export-{}-{nanos}-{attempt}",
                std::process::id()
            ));
            match OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
            {
                Ok(file) => {
                    std::fs::remove_file(&path).map_err(cannot)?;
                    return Ok(Sink::Anonymous(file));
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && attempt < 8 => {
                    attempt += 1;
                }
                Err(error) => return Err(cannot(error)),
            }
        }
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), CliError> {
        let file = match self {
            Sink::Beside(partial) => partial.writer(),
            Sink::Anonymous(file) => file,
        };
        file.write_all(bytes)
            .map_err(|error| CliError::Invalid(format!("cannot write the export: {error}")))
    }

    fn discard(self) {
        if let Sink::Beside(partial) = self {
            partial.discard();
        }
    }

    /// Puts the file where it was asked for. Nothing is there before this.
    fn publish(self) -> Result<(), CliError> {
        match self {
            Sink::Beside(mut partial) => {
                partial.writer().sync_all()?;
                partial.publish()
            }
            Sink::Anonymous(mut file) => {
                file.seek(SeekFrom::Start(0))?;
                let mut out = crate::output::stdout_bytes();
                std::io::copy(&mut file, &mut out)?;
                out.flush()?;
                Ok(())
            }
        }
    }
}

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
    let transfer = poll::start(remote, json!({ "export": export }))?;
    let id = poll::id(&transfer).to_string();
    let transfer = match poll::follow(remote, &id, |_| false, |_| {}) {
        Ok(Sent::Answered(transfer)) => transfer,
        Ok(Sent::Stopped) => {
            poll::cancel(remote, &id)?;
            return stopped();
        }
        Err(error) => {
            poll::leave(remote, &id);
            return Err(error);
        }
    };
    if poll::phase(&transfer) != "completed" {
        return Err(super::ended_badly(&transfer));
    }
    let report = transfer.get("report").cloned().unwrap_or(Value::Null);
    let mut sink = Sink::open(output)?;
    match download(remote, &id, &mut sink) {
        Ok(true) => {}
        Ok(false) => {
            sink.discard();
            return stopped();
        }
        Err(error) => {
            sink.discard();
            return Err(error);
        }
    }
    sink.publish()?;
    Ok(Some(report))
}

/// Answers false when a Ctrl-C stopped the download.
fn download(remote: &Remote, id: &str, sink: &mut Sink) -> Result<bool, CliError> {
    let (_, mut reader) = remote.stream(&file_request(id))?;
    let mut buffer = vec![0u8; CHUNK];
    loop {
        if interrupt::stop().load(Ordering::Acquire) {
            return Ok(false);
        }
        let read = match reader.read(&mut buffer) {
            Ok(0) => return Ok(true),
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => {
                return Err(CliError::Invalid(format!(
                    "the export's file stopped arriving ({error}); nothing was written, and marfa transfers file {} fetches it again",
                    crate::hint::shell_word(id)
                )));
            }
        };
        sink.write(&buffer[..read])?;
    }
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
