mod args;
pub(super) mod download;
mod export;
#[cfg(test)]
pub(crate) mod fake;
pub(super) mod poll;
mod show;
#[cfg(test)]
mod tests;

use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;
use std::sync::atomic::Ordering;

use marfa_rules::schema::OWN_TABLE;
use serde_json::{Map, Value, json};

pub use args::{ItemsExportArgs, ItemsImportArgs, RowsExportArgs, RowsImportArgs};
pub use export::{items_export, rows_export};

use crate::error::{CliError, Exit};
use crate::interrupt;
use crate::output::{Printer, printable};
use crate::remote::Remote;
use args::{ImportArgs, path_piece};
use poll::Sent;
use show::{Finishing, Preview, Report, Undoing, qualified};

const STOPPED_BEFORE_SAVING: &str =
    "Stopped by Ctrl-C while the file was being read for the preview. Nothing was saved.";
/// The longest a header is held as a new table's column label.
const LABEL_CHARS: usize = 100;

enum Place {
    Rows { item: String, table: String },
    NewTable { title: String, kinds: Vec<String> },
    Items { type_id: String, name: String },
}

impl Place {
    fn noun(&self) -> &'static str {
        match self {
            Place::Items { .. } => "items",
            _ => "rows",
        }
    }

    fn fields(&self) -> Map<String, Value> {
        let mut fields = Map::new();
        match self {
            Place::Rows { item, table } => {
                fields.insert("item".into(), json!(item));
                fields.insert("table".into(), json!(table));
            }
            Place::NewTable { title, .. } => {
                fields.insert("new_table".into(), json!(title));
            }
            Place::Items { type_id, name } => {
                fields.insert("type".into(), json!(type_id));
                fields.insert("name".into(), json!(name));
            }
        }
        fields
    }
}

struct Given<'a> {
    file: &'a str,
    flags: &'a ImportArgs,
    links: &'a [String],
}

impl Given<'_> {
    /// Each header a `--link` names, with its edge type, as the server reads `HEADER=EDGE_TYPE:TARGET`.
    fn linked(&self) -> Vec<(String, String)> {
        self.links
            .iter()
            .filter_map(|link| {
                let (header, rest) = link.rsplit_once('=')?;
                let (edge_type, _) = rest.split_once(':')?;
                Some((header.to_string(), edge_type.to_string()))
            })
            .collect()
    }
}

#[derive(Default)]
struct Rerun {
    keyed: bool,
    id_keyed: bool,
    maps: Vec<(String, String)>,
}

impl Rerun {
    fn of(preview: &Preview, place: &Place, flags: &ImportArgs) -> Rerun {
        let routes_id = preview
            .columns
            .iter()
            .any(|column| column.to.as_deref() == Some("id"));
        if !matches!(place, Place::NewTable { .. }) {
            return Rerun {
                keyed: flags.match_key.is_some() || flags.match_id.is_some() || routes_id,
                ..Rerun::default()
            };
        }
        let by_flag = flags.match_key.is_some();
        Rerun {
            keyed: by_flag,
            id_keyed: !by_flag && routes_id,
            maps: rerun_maps(preview, flags),
        }
    }
}

/// A header the person mapped is always named; the rest only where the table's columns would not find them, since a label holds only the first 100 characters of its header.
fn rerun_maps(preview: &Preview, flags: &ImportArgs) -> Vec<(String, String)> {
    let Some(table) = &preview.new_table else {
        return Vec::new();
    };
    let names = table.names();
    let label = |name: &str| -> String {
        preview
            .columns
            .iter()
            .find(|column| column.to.as_deref() == Some(name))
            .map(|column| column.header.trim().chars().take(LABEL_CHARS).collect())
            .unwrap_or_default()
    };
    let found = |wanted: &str| -> Vec<&str> {
        let held: Vec<&str> = names
            .iter()
            .copied()
            .filter(|name| *name == wanted)
            .collect();
        if held.is_empty() {
            names
                .iter()
                .copied()
                .filter(|name| label(name) == wanted)
                .collect()
        } else {
            held
        }
    };
    let mapped = |header: &str| {
        flags
            .map
            .iter()
            .any(|map| map.rsplit_once('=').is_some_and(|(held, _)| held == header))
    };
    preview
        .columns
        .iter()
        .filter_map(|column| {
            let to = column.to.as_deref().filter(|to| names.contains(to))?;
            (mapped(&column.header) || found(column.header.trim()) != [to])
                .then(|| (column.header.clone(), to.to_string()))
        })
        .collect()
}

pub fn rows_import(args: RowsImportArgs, remote: &Remote, out: &Printer) -> Result<Exit, CliError> {
    let target = args.target.as_slice();
    let (place, file) = match (&args.new_table, target) {
        (Some(title), [file]) => (
            Place::NewTable {
                title: title.clone(),
                kinds: args.kind.clone(),
            },
            file,
        ),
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
    let fields = args.file.fields(&args.kind)?;
    let given = Given {
        file,
        flags: &args.file,
        links: &[],
    };
    import(Path::new(file), fields, place, &given, remote, out)
}

pub fn items_import(
    args: ItemsImportArgs,
    remote: &Remote,
    out: &Printer,
) -> Result<Exit, CliError> {
    let mut fields = args.options.fields(&[])?;
    if !args.link.is_empty() {
        fields.insert("links".into(), json!(args.link));
    }
    let place = Place::Items {
        type_id: args.type_id.clone(),
        name: args.name.clone(),
    };
    let file = args.file.to_string_lossy();
    let given = Given {
        file: &file,
        flags: &args.options,
        links: &args.link,
    };
    import(&args.file, fields, place, &given, remote, out)
}

fn agrees(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// The wait is in slices, since Ctrl-C raises a stop and does not interrupt a read.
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

fn options_again(flags: &ImportArgs, maps: &[String], links: &[String]) -> Vec<String> {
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
    for map in maps {
        put("--map", map);
    }
    for link in links {
        put("--link", link);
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

fn finishing(report: &Report, place: &Place, given: &Given, rerun: &Rerun) -> Option<Finishing> {
    if !report.accounted() {
        // Some records may be saved and none is known, so no command is safe to offer.
        return report.stopped.as_ref().map(|_| Finishing {
            command: None,
            note: "Check what was imported before you import again, because running the import again could save some records twice.".into(),
        });
    }
    let unfinished = report.stopped.is_some()
        || report.links_not_written_total() > 0
        || report.failed_total() > 0
        || report.unsettled_total() > 0
        || report.not_attempted.unwrap_or_default() > 0;
    if !unfinished {
        return None;
    }
    let word = crate::hint::shell_word;
    let holds_rows = report.created.unwrap_or_default() + report.updated.unwrap_or_default() > 0
        || report.unsettled_total() > 0;
    let keyed = rerun.keyed;
    // Run again from the start, a new table's columns are made the same way
    // and need no mapping beyond the person's own. Run against the table that
    // was made, they are found by what the first run recorded.
    let own_maps = given.flags.map.clone();
    let table_maps: Vec<String> = match place {
        Place::NewTable { .. } => rerun
            .maps
            .iter()
            .map(|(header, name)| format!("{header}={name}"))
            .collect(),
        _ => own_maps.clone(),
    };
    let command_with = |head: String, maps: &[String]| {
        let options = options_again(given.flags, maps, given.links).join(" ");
        let tail = if options.is_empty() {
            String::new()
        } else {
            format!(" {options}")
        };
        format!("{head} {}{tail}", word(given.file))
    };
    let command = |head: String| command_with(head, &table_maps);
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
        Place::Rows { .. } if holds_rows && !keyed => Finishing {
            command: None,
            note: "The table now holds rows from this import, and without a key a second run would add them again. To finish, run the import again with --match-key and the file's column that tells each row apart (the key finds the saved rows and leaves them as they are). To start again, undo what was saved with the commands above.".into(),
        },
        Place::Rows { item, table } => Finishing {
            command: Some(rows_into(item, table)),
            note: if keyed {
                "Rows already saved are found again by the key, and are left as they are. To send the rest, run the import again:".into()
            } else {
                "Nothing was saved, so the same command can be run again:".into()
            },
        },
        Place::NewTable { title, kinds } => {
            let hidden = rerun
                .maps
                .iter()
                .any(|(header, name)| printable(header) != *header || printable(name) != *name);
            match (&report.table, &report.table_maybe) {
                (Some(table), _) if rerun.id_keyed => {
                    let start = if holds_rows {
                        "To start again, undo what was saved with the commands above, and"
                    } else {
                        "To start again,"
                    };
                    Finishing {
                        command: None,
                        note: format!(
                            "The file's id column gives each row its id, so a second run into the table that was made would refuse the rows not yet sent. {start} marfa items trash {} moves the table that was made to the bin, and the same command then makes a new one.",
                            word(table)
                        ),
                    }
                }
                (Some(table), _) if holds_rows && !keyed => Finishing {
                    command: None,
                    note: format!(
                        "The table now holds rows from this import, and without a key a second run would add them again. To finish, run the import again with --match-key and the file's column that tells each row apart (the key finds the saved rows and leaves them as they are). To start again, undo what was saved with the commands above, and marfa items trash {} moves the table that was made to the bin.",
                        word(table)
                    ),
                },
                (Some(_), _) if hidden => Finishing {
                    command: None,
                    note: "A column header in the file holds a control character, so no command can name it. Rename it in the file, and run the import again against the table that was made with --match-key set if rows were saved.".into(),
                },
                (Some(table), _) => Finishing {
                    command: Some(rows_into(table, OWN_TABLE)),
                    note: if keyed {
                        "The new table was made and holds the saved rows, which the key finds again. To send the rest into it, run the import against that table:".into()
                    } else {
                        "The new table was made and holds no rows. To send them into it, run the import against that table:".into()
                    },
                },
                (None, Some(id)) => Finishing {
                    command: None,
                    note: format!(
                        "The table may have been made: no answer came that says whether it was. Check with marfa items get {} before importing again, so a second table is not made. If it exists, marfa items trash {} moves it to the bin.",
                        word(id),
                        word(id)
                    ),
                },
                (None, None) => {
                    let mut head = format!("marfa rows import --new-table {}", word(title));
                    for kind in kinds {
                        head.push_str(&format!(" --kind {}", word(kind)));
                    }
                    Finishing {
                        command: Some(command_with(head, &own_maps)),
                        note: "No table was made and nothing was saved, so the same command can be run again:".into(),
                    }
                }
            }
        }
    })
}

fn print_lines(out: &Printer, lines: &[String]) -> Result<(), CliError> {
    for line in lines {
        out.line(line)?;
    }
    Ok(())
}

fn document(
    preview: Option<&Value>,
    report: Option<&Value>,
    saved: bool,
    finishing: Option<&Finishing>,
) -> Value {
    let mut document = json!({ "preview": preview, "saved": saved });
    if let Some(report) = report {
        document["report"] = show::report_json(report, finishing);
    }
    document
}

fn undoing(place: &Place, report: &Report) -> Undoing {
    match place {
        Place::Rows { item, table } => Undoing::Rows {
            item: item.clone(),
            table: table.clone(),
        },
        Place::NewTable { .. } => Undoing::Rows {
            item: report.table.clone().unwrap_or_default(),
            table: OWN_TABLE.to_string(),
        },
        Place::Items { type_id, name } => Undoing::Items {
            type_id: type_id.clone(),
            name: name.clone(),
        },
    }
}

fn typed<T: serde::de::DeserializeOwned + Default>(value: Option<&Value>) -> T {
    value
        .filter(|value| !value.is_null())
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default()
}

/// The server leaves out a transfer's preview and report once its holder may no longer read where it writes or what it exports.
pub(super) fn withheld(transfer: &Value) -> bool {
    transfer.get("withheld").and_then(Value::as_bool) == Some(true)
}

pub(super) fn withheld_error(id: &str) -> CliError {
    CliError::Invalid(format!(
        "the transfer {id} holds records this credential may no longer read, so Marfa withheld them"
    ))
}

/// The `size_bytes` the file of a transfer must come to, or why the transfer has no file to fetch.
pub(super) fn exportable(transfer: &Value) -> Result<u64, CliError> {
    let id = poll::id(transfer);
    if transfer.get("kind").and_then(Value::as_str) == Some("import") {
        return Err(CliError::Invalid(format!(
            "the transfer {id} is an import, which has no file"
        )));
    }
    let phase = poll::phase(transfer);
    if phase != "completed" {
        return Err(if poll::ended(transfer) {
            ended_badly(transfer)
        } else {
            CliError::Invalid(format!(
                "the transfer {id} is {phase}, so its file is not ready"
            ))
        });
    }
    if withheld(transfer) {
        return Err(withheld_error(id));
    }
    transfer
        .get("report")
        .and_then(|report| report.get("size_bytes"))
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            CliError::Invalid(format!(
                "the report of the export {id} holds no size_bytes, so its file cannot be checked"
            ))
        })
}

/// Why a transfer ended without what the command waited for, with the server's code and message.
pub(super) fn ended_badly(transfer: &Value) -> CliError {
    let error = transfer.get("error");
    let text = |field: &str| {
        error
            .and_then(|error| error.get(field))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let (code, message) = (text("code"), text("message"));
    let phase = poll::phase(transfer);
    let id = poll::id(transfer);
    if code.is_empty() {
        CliError::Invalid(format!("the transfer {id} ended {phase}"))
    } else if message.is_empty() {
        CliError::Invalid(format!("the transfer {id} ended {phase} ({code})"))
    } else {
        CliError::Invalid(format!(
            "the transfer {id} ended {phase} ({code}): {message}"
        ))
    }
}

/// Shows how far the write has gone on a terminal, on one line it rewrites.
struct Progress {
    shown: bool,
    on: bool,
}

impl Progress {
    fn new(out: &Printer) -> Progress {
        Progress {
            shown: false,
            on: !out.json && crate::output::stderr_is_terminal(),
        }
    }

    fn show(&mut self, transfer: &Value) {
        if !self.on {
            return;
        }
        let progress = transfer.get("progress");
        let count = |field: &str| {
            progress
                .and_then(|progress| progress.get(field))
                .and_then(Value::as_u64)
                .unwrap_or(0)
        };
        let mut err = crate::output::stderr();
        let _ = write!(
            err,
            "\rSent {} of {} records.",
            count("sent"),
            count("records")
        );
        let _ = err.flush();
        self.shown = true;
    }

    fn end(&mut self) {
        if self.shown {
            crate::errln!("");
            self.shown = false;
        }
    }
}

fn import(
    path: &Path,
    mut fields: Map<String, Value>,
    place: Place,
    given: &Given,
    remote: &Remote,
    out: &Printer,
) -> Result<Exit, CliError> {
    let flags = given.flags;
    let format = flags.format_of(path)?;
    let noun = place.noun();

    // Ctrl-C raises a stop from here on, so that no request is cut off and a
    // run that stops says what it saved.
    interrupt::stop_on_interrupt();
    let hash = poll::upload(remote, path)?;
    if interrupt::stop().load(Ordering::Acquire) {
        out.line("Stopped by Ctrl-C. Nothing was saved.")?;
        interrupt::ended_by_interrupt();
        return Ok(Exit::Refused);
    }
    fields.insert("blob".into(), json!(hash));
    fields.insert("format".into(), json!(format.word()));
    fields.extend(place.fields());
    let transfer = poll::start(remote, json!({ "import": fields }))?;
    let id = poll::id(&transfer).to_string();
    let previewed = |transfer: &Value| poll::phase(transfer) == "previewed";
    let transfer = match poll::follow(remote, &id, previewed, |_| {}) {
        Ok(Sent::Answered(transfer)) => transfer,
        Ok(Sent::Stopped) => {
            poll::stop(remote, &id, "import")?;
            if out.json {
                out.value(&document(None, None, false, None))?;
            }
            crate::errln!("{STOPPED_BEFORE_SAVING}");
            interrupt::ended_by_interrupt();
            return Ok(Exit::Refused);
        }
        Err(error) => {
            poll::cancel_once_or_name(remote, &id, "import");
            return Err(error);
        }
    };
    if !previewed(&transfer) {
        return Err(ended_badly(&transfer));
    }
    if withheld(&transfer) {
        poll::cancel_or_name(remote, &id, "import")?;
        return Err(withheld_error(&id));
    }
    let preview_value = transfer.get("preview").cloned().unwrap_or(Value::Null);
    let preview: Preview = typed(Some(&preview_value));
    let rerun = Rerun::of(&preview, &place, flags);
    if !out.json {
        print_lines(out, &show::preview_text(&preview, &given.linked(), noun))?;
    }

    let counts = preview.counts;
    let writes = counts.new + counts.changed > 0 || matches!(place, Place::NewTable { .. });
    if flags.preview {
        poll::cancel_or_name(remote, &id, "import")?;
        if out.json {
            out.value(&document(Some(&preview_value), None, false, None))?;
        } else {
            out.line("Nothing was saved: --preview only shows what would change.")?;
        }
        return Ok(if counts.refused > 0 {
            Exit::Refused
        } else {
            Exit::Done
        });
    }
    if writes && !flags.yes {
        if !at_terminal(out) {
            let _ = poll::cancel_or_name(remote, &id, "import");
            if out.json {
                out.value(&document(Some(&preview_value), None, false, None))?;
            }
            return Err(CliError::Usage(
                "nothing was saved: add --yes to save what the preview shows (no prompt is shown with --json or without a terminal), or --preview to look only".into(),
            ));
        }
        if crate::output::unread() {
            poll::cancel_or_name(remote, &id, "import")?;
            return Err(CliError::Usage(
                "nothing was saved: standard output closed before the preview was shown, so there was nothing to agree to; add --yes to save without seeing it".into(),
            ));
        }
        let question = format!(
            "Save {} and {}?",
            qualified(counts.new, "new", noun),
            qualified(counts.changed, "changed", noun)
        );
        let answer = ask(&question);
        if matches!(answer, Ok(None)) {
            poll::stop(remote, &id, "import")?;
        } else if !matches!(answer, Ok(Some(true))) {
            poll::cancel_or_name(remote, &id, "import")?;
        }
        match answer? {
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

    poll::confirm(remote, &id)?;
    let mut progress = Progress::new(out);
    let followed = poll::follow(remote, &id, |_| false, |transfer| progress.show(transfer));
    progress.end();
    let (transfer, stopped) = match followed {
        Ok(Sent::Answered(transfer)) => (transfer, false),
        Ok(Sent::Stopped) => (poll::stop(remote, &id, "import")?, true),
        Err(error) => {
            poll::goes_on("import", &id);
            return Err(error);
        }
    };
    let report_value = transfer.get("report").cloned().unwrap_or(Value::Null);
    let report: Report = typed(Some(&report_value));
    let finish = finishing(&report, &place, given, &rerun);
    if !report_value.is_null() {
        if out.json {
            out.value(&document(
                Some(&preview_value),
                Some(&report_value),
                true,
                finish.as_ref(),
            ))?;
        } else {
            print_lines(
                out,
                &show::report_text(&report, noun, &undoing(&place, &report), finish.as_ref()),
            )?;
        }
    }
    if stopped {
        interrupt::ended_by_interrupt();
        return Ok(Exit::Refused);
    }
    if poll::phase(&transfer) != "completed" {
        return Err(ended_badly(&transfer));
    }
    Ok(if report.complete {
        Exit::Done
    } else {
        Exit::Refused
    })
}
