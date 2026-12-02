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
use show::{Finishing, Plan, Undoing, qualified};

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

/// What the person gave an import to read, kept to print the command that
/// finishes it.
struct Given<'a> {
    file: &'a str,
    flags: &'a ImportArgs,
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
    let given = Given {
        file,
        flags: &args.file,
    };
    import(sheet, import_target, options, place, &given, remote, out)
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
    let file = args.file.to_string_lossy();
    let given = Given {
        file: &file,
        flags: &args.options,
    };
    import(sheet, import_target, options, place, &given, remote, out)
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
    Plan {
        routing,
        new_table,
        hints: import.column_hints().to_vec(),
    }
}

/// The options of the import that carry over to running it again: how the
/// file is read and how its columns go, not what only the first run decided.
fn options_again(flags: &ImportArgs) -> Vec<String> {
    use clap::ValueEnum;
    let word = crate::hint::shell_word;
    let mut words: Vec<String> = Vec::new();
    let mut put = |name: &str, value: &str| {
        words.push(name.to_string());
        words.push(word(value));
    };
    if let Some(format) = flags.format.and_then(|format| format.to_possible_value()) {
        put("--format", format.get_name());
    }
    if let Some(sheet) = &flags.sheet {
        put("--sheet", sheet);
    }
    if let Some(encoding) = &flags.encoding {
        put("--encoding", encoding);
    }
    for map in &flags.map {
        put("--map", map);
    }
    for skip in &flags.skip {
        put("--skip", skip);
    }
    if let Some(key) = &flags.match_key {
        put("--match-key", key);
    }
    if let Some(id) = &flags.match_id {
        put("--match-id", id);
    }
    for format in &flags.date_format {
        put("--date-format", format);
    }
    if let Some(zone) = &flags.time_zone {
        put("--time-zone", zone);
    }
    if flags.blanks == args::Blanks::Clear {
        put("--blanks", "clear");
    }
    if flags.yes {
        words.push("--yes".into());
    }
    words
}

/// How to finish an import that stopped or lost records, none where nothing
/// is left to send.
fn finishing(report: &Report, place: &Place, given: &Given, keyed: bool) -> Option<Finishing> {
    let unfinished = report.stopped.is_some()
        || !report.failed.is_empty()
        || !report.unsettled.is_empty()
        || report.not_attempted > 0;
    if !unfinished {
        return None;
    }
    let word = crate::hint::shell_word;
    let holds_rows = report.created + report.updated > 0 || !report.unsettled.is_empty();
    let options = options_again(given.flags).join(" ");
    let command = |head: String| {
        let tail = if options.is_empty() {
            String::new()
        } else {
            format!(" {options}")
        };
        format!("{head} {}{tail}", word(given.file))
    };
    let rows_into = |item: &str, table: &str| {
        command(format!("marfa rows import {} {}", word(item), word(table)))
    };
    Some(match place {
        Place::Items { type_id, name } => Finishing {
            command: Some(command(format!(
                "marfa items import --type {} --as {}",
                word(type_id),
                word(name)
            ))),
            note: "Items already saved are found again by their key under the import's source, and are left as they are. To send the rest, run the import again:".into(),
        },
        Place::Rows { .. } | Place::NewTable if holds_rows && !keyed => {
            let start = match (place, &report.table) {
                (Place::NewTable, Some(table)) => format!(
                    " To start again, undo what was saved with the commands above, and marfa items trash {} moves the table that was made to the bin.",
                    word(table)
                ),
                _ => " To start again, undo what was saved with the commands above.".into(),
            };
            Finishing {
                command: None,
                note: format!(
                    "The table now holds rows from this import, and without a key a second run would add them again. To finish, run the import again with --match-key and the file's column that tells each row apart (the key finds the saved rows and leaves them as they are).{start}"
                ),
            }
        }
        Place::Rows { item, table } => Finishing {
            command: Some(rows_into(item, table)),
            note: if keyed {
                "Rows already saved are found again by the key, and are left as they are. To send the rest, run the import again:".into()
            } else {
                "Nothing was saved, so the same command can be run again:".into()
            },
        },
        Place::NewTable => match &report.table {
            Some(table) => Finishing {
                command: Some(rows_into(table, OWN_TABLE)),
                note: if keyed {
                    "The new table was made and holds the saved rows, which the key finds again. To send the rest into it, run the import against that table:".into()
                } else {
                    "The new table was made and holds no rows. To send them into it, run the import against that table:".into()
                },
            },
            None => Finishing {
                command: None,
                note: "No table was made and nothing was saved, so the same command can be run again.".into(),
            },
        },
    })
}

fn print_lines(out: &Printer, lines: &[String]) -> Result<(), CliError> {
    for line in lines {
        out.line(line)?;
    }
    Ok(())
}

fn document(
    preview: &Value,
    report: Option<&Report>,
    saved: bool,
    finishing: Option<&Finishing>,
) -> Value {
    let mut document = json!({ "preview": preview, "saved": saved });
    if let Some(report) = report {
        document["report"] = show::report_json(report, saved, finishing);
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
    given: &Given,
    remote: &Remote,
    out: &Printer,
) -> Result<Exit, CliError> {
    let flags = given.flags;
    let title = match &target {
        Target::NewTable { title } => Some(title.clone()),
        _ => None,
    };
    let import = Import::new(sheet, target, options).map_err(refused)?;
    let plan = plan_of(&import, &place, title.as_deref());
    let keyed = import.key_header().is_some();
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
            let finish = finishing(&report, &place, given, keyed);
            if out.json {
                let preview = report.preview.clone().unwrap_or_default();
                let shown = show::preview_json(&preview, &plan);
                out.value(&document(&shown, Some(&report), false, finish.as_ref()))?;
            } else {
                let lines =
                    show::report_text(&report, noun, &undoing(&place, &report), finish.as_ref());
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
            out.value(&document(&preview_value, None, false, None))?;
        } else {
            out.line("Nothing was saved: --preview only shows what would change.")?;
        }
        // A save refuses the same records, and exits the same way.
        return Ok(if counts.refused > 0 {
            Exit::Refused
        } else {
            Exit::Done
        });
    }
    if writes && !flags.yes {
        if !at_terminal(out) {
            if out.json {
                out.value(&document(&preview_value, None, false, None))?;
            }
            return Err(CliError::Usage(
                "nothing was saved: add --yes to save what the preview shows (no prompt is shown with --json or without a terminal), or --preview to look only".into(),
            ));
        }
        let question = format!(
            "Save {} and {}?",
            qualified(counts.new, "new", noun),
            qualified(counts.changed, "changed", noun)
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
    let finish = finishing(&report, &place, given, keyed);
    if out.json {
        out.value(&document(
            &preview_value,
            Some(&report),
            true,
            finish.as_ref(),
        ))?;
    } else {
        print_lines(
            out,
            &show::report_text(&report, noun, &undoing(&place, &report), finish.as_ref()),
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
