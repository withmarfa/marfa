//! `rows import`, `rows export`, `items import` and `items export`: files of
//! rows and items, read and written by `marfa-transfer` and moved to and
//! from the instance through the API.

mod args;
mod drive;
mod export;
mod show;
#[cfg(test)]
pub(crate) mod standing;
mod target;
#[cfg(test)]
mod tests;

use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;
use std::sync::atomic::Ordering;

use marfa_rules::schema::OWN_TABLE;
use marfa_transfer::{Import, Machine, Options, Preview, Report, Sheet, Target};
use serde_json::{Value, json};

pub use args::{ItemsExportArgs, ItemsImportArgs, RowsExportArgs, RowsImportArgs};
pub use export::{items_export, rows_export};

use crate::error::{CliError, Exit};
use crate::interrupt;
use crate::output::Printer;
use crate::remote::Remote;
use args::{ImportArgs, path_piece, refused};
use drive::Ended;
use show::{Plan, Undoing};

const STOPPED_BEFORE_SAVING: &str =
    "Stopped by Ctrl-C while Marfa was being read for the preview. Nothing was saved.";

/// What an import writes to, for what it says and prints to undo it.
enum Place {
    Rows { item: String, table: String },
    NewTable,
    Items { type_id: String, name: String },
}

impl Place {
    fn noun(&self) -> &'static str {
        match self {
            Place::Items { .. } => "items",
            _ => "rows",
        }
    }
}

pub fn rows_import(args: RowsImportArgs, remote: &Remote, out: &Printer) -> Result<Exit, CliError> {
    let target = args.target.as_slice();
    let (place, file) = match (&args.new_table, target) {
        (Some(_), [file]) => (Place::NewTable, file),
        (None, [item, table, file]) => {
            path_piece(item, "the item id")?;
            path_piece(table, "the table name")?;
            (
                Place::Rows {
                    item: item.clone(),
                    table: table.clone(),
                },
                file,
            )
        }
        (Some(_), _) => {
            return Err(CliError::Usage(
                "with --new-table, name only the file to read".into(),
            ));
        }
        (None, _) => {
            return Err(CliError::Usage(
                "name the item id, the table and the file, or give --new-table with the file"
                    .into(),
            ));
        }
    };
    let path = Path::new(file);
    let sheet = args.file.sheet(path)?;
    let options = args.file.options("", &args.kind)?;
    let import_target = match (&place, &args.new_table) {
        (Place::Rows { item, table }, _) => Target::Rows {
            item: item.clone(),
            table: table.clone(),
            columns: target::table_columns(remote, item, table)?,
        },
        (_, Some(title)) => Target::NewTable {
            title: title.clone(),
        },
        _ => return Err(CliError::Usage("name a table or give --new-table".into())),
    };
    import(
        sheet,
        import_target,
        options,
        place,
        &args.file,
        remote,
        out,
    )
}

pub fn items_import(
    args: ItemsImportArgs,
    remote: &Remote,
    out: &Printer,
) -> Result<Exit, CliError> {
    let sheet = args.options.sheet(&args.file)?;
    let options = args.options.options(&args.name, &[])?;
    let import_target = Target::Items {
        type_id: args.type_id.clone(),
        fields: target::type_fields(remote, &args.type_id)?,
    };
    let place = Place::Items {
        type_id: args.type_id,
        name: args.name,
    };
    import(
        sheet,
        import_target,
        options,
        place,
        &args.options,
        remote,
        out,
    )
}

fn agrees(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// What the person answered, or `None` when Ctrl-C came first. The wait is in
/// slices, since Ctrl-C raises a stop and does not interrupt a read.
fn ask(question: &str) -> Result<Option<bool>, CliError> {
    {
        let mut err = crate::output::stderr();
        write!(err, "{question} [y/N] ")?;
        err.flush()?;
    }
    loop {
        if interrupt::stop().load(Ordering::Acquire) {
            crate::errln!("");
            return Ok(None);
        }
        let mut input = libc::pollfd {
            fd: libc::STDIN_FILENO,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one initialized `pollfd` is passed, with a count of one.
        let ready = unsafe { libc::poll(&mut input, 1, 200) };
        if ready > 0 {
            break;
        }
    }
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    Ok(Some(agrees(&answer)))
}

fn at_terminal(out: &Printer) -> bool {
    !out.json && std::io::stdin().is_terminal() && crate::output::stderr_is_terminal()
}

fn plan_of(import: &Import, place: &Place, target_title: Option<&str>) -> Plan {
    let routing = import
        .routing()
        .into_iter()
        .map(|(header, to)| (header.to_string(), to.map(str::to_string)))
        .collect();
    let new_table = match (place, import.new_columns()) {
        (Place::NewTable, Some(columns)) => Some((
            target_title.unwrap_or_default().to_string(),
            columns
                .iter()
                .map(|(name, definition)| {
                    let kind = definition
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or("string");
                    format!("{name} ({kind})")
                })
                .collect(),
        )),
        _ => None,
    };
    Plan { routing, new_table }
}

fn print_lines(out: &Printer, lines: &[String]) -> Result<(), CliError> {
    for line in lines {
        out.line(line)?;
    }
    Ok(())
}

fn document(preview: &Value, report: Option<&Report>, saved: bool) -> Value {
    let mut document = json!({ "preview": preview, "saved": saved });
    if let Some(report) = report {
        document["report"] = show::report_json(report, saved);
    }
    document
}

fn undoing(place: &Place, report: &Report) -> Undoing {
    match place {
        Place::Rows { item, table } => Undoing::Rows {
            item: item.clone(),
            table: table.clone(),
        },
        Place::NewTable => Undoing::Rows {
            item: report.table.clone().unwrap_or_default(),
            table: OWN_TABLE.to_string(),
        },
        Place::Items { type_id, name } => Undoing::Items {
            type_id: type_id.clone(),
            name: name.clone(),
        },
    }
}

/// Shows what the file would do, asks, and saves.
fn import(
    sheet: Sheet,
    target: Target,
    options: Options,
    place: Place,
    flags: &ImportArgs,
    remote: &Remote,
    out: &Printer,
) -> Result<Exit, CliError> {
    let title = match &target {
        Target::NewTable { title } => Some(title.clone()),
        _ => None,
    };
    let import = Import::new(sheet, target, options).map_err(refused)?;
    let plan = plan_of(&import, &place, title.as_deref());
    let noun = place.noun();

    // Ctrl-C raises a stop from here on, so that no request is cut off and a
    // run that stops says what it saved.
    interrupt::stop_on_interrupt();
    let mut said = |line: &str| crate::errln!("{line}");
    let mut machine = Machine::new(import, false);
    let first = machine.start();
    let report = match drive::run(&mut machine, first, remote, true, &mut said) {
        Ended::Finished(report) => report,
        Ended::Stopped(mut report) => {
            report.stopped = Some(STOPPED_BEFORE_SAVING.into());
            if out.json {
                let preview = report.preview.clone().unwrap_or_default();
                let shown = show::preview_json(&preview, &plan);
                out.value(&document(&shown, Some(&report), false))?;
            } else {
                let lines = show::report_text(&report, noun, &undoing(&place, &report));
                print_lines(out, &lines)?;
            }
            interrupt::ended_by_interrupt();
            return Ok(Exit::Refused);
        }
        Ended::Failed(_, error) => return Err(error),
    };
    if let Some(stopped) = &report.stopped {
        return Err(CliError::Invalid(stopped.clone()));
    }
    let preview: Preview = report.preview.clone().unwrap_or_default();
    let preview_value = show::preview_json(&preview, &plan);
    if !out.json {
        print_lines(out, &show::preview_text(&preview, &plan, noun))?;
    }

    let counts = preview.counts();
    let writes = counts.new + counts.changed > 0 || matches!(place, Place::NewTable);
    if flags.preview {
        if out.json {
            out.value(&document(&preview_value, None, false))?;
        } else {
            out.line("Nothing was saved: --preview only shows what would change.")?;
        }
        return Ok(Exit::Done);
    }
    if writes && !flags.yes {
        if !at_terminal(out) {
            if out.json {
                out.value(&document(&preview_value, None, false))?;
            }
            return Err(CliError::Usage(
                "nothing was saved: add --yes to save what the preview shows (no prompt is shown with --json or without a terminal), or --preview to look only".into(),
            ));
        }
        let question = format!(
            "Save {} new and {} changed {noun}?",
            counts.new, counts.changed
        );
        match ask(&question)? {
            Some(true) => {}
            Some(false) => {
                out.line("Nothing was saved.")?;
                return Ok(Exit::Done);
            }
            None => {
                out.line("Stopped by Ctrl-C. Nothing was saved.")?;
                interrupt::ended_by_interrupt();
                return Ok(Exit::Refused);
            }
        }
    }

    let step = machine.confirm();
    let ended = drive::run(&mut machine, step, remote, true, &mut said);
    let (report, error, stopped) = match ended {
        Ended::Finished(report) => (report, None, false),
        Ended::Stopped(report) => (report, None, true),
        Ended::Failed(report, error) => (report, Some(error), false),
    };
    if out.json {
        out.value(&document(&preview_value, Some(&report), true))?;
    } else {
        print_lines(
            out,
            &show::report_text(&report, noun, &undoing(&place, &report)),
        )?;
    }
    if let Some(error) = error {
        return Err(error);
    }
    if stopped {
        interrupt::ended_by_interrupt();
        return Ok(Exit::Refused);
    }
    Ok(if report.complete() {
        Exit::Done
    } else {
        Exit::Refused
    })
}
