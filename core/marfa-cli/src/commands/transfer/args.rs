use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use clap::{ArgGroup, Args, ValueEnum};
use serde_json::{Map, Value, json};

use crate::error::CliError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum FileFormat {
    Csv,
    Tsv,
    Json,
    Jsonl,
    Xlsx,
}

impl FileFormat {
    pub fn word(self) -> &'static str {
        match self {
            FileFormat::Csv => "csv",
            FileFormat::Tsv => "tsv",
            FileFormat::Json => "json",
            FileFormat::Jsonl => "jsonl",
            FileFormat::Xlsx => "xlsx",
        }
    }

    fn of_extension(extension: &str) -> Option<FileFormat> {
        match extension.to_ascii_lowercase().as_str() {
            "csv" => Some(FileFormat::Csv),
            "tsv" => Some(FileFormat::Tsv),
            "json" => Some(FileFormat::Json),
            "jsonl" | "ndjson" => Some(FileFormat::Jsonl),
            "xlsx" => Some(FileFormat::Xlsx),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ExportFormat {
    Csv,
    Tsv,
    Json,
    Jsonl,
}

impl ExportFormat {
    pub fn word(self) -> &'static str {
        match self {
            ExportFormat::Csv => "csv",
            ExportFormat::Tsv => "tsv",
            ExportFormat::Json => "json",
            ExportFormat::Jsonl => "jsonl",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Blanks {
    Skip,
    Clear,
}

/// What both imports read the file with and decide before saving.
#[derive(Debug, Args)]
pub struct ImportArgs {
    /// The file's format. Left out, the file's extension names it.
    #[arg(long, value_enum)]
    pub format: Option<FileFormat>,
    /// The sheet of a workbook to read, by name. A workbook with several
    /// sheets needs one.
    #[arg(long, value_name = "NAME")]
    pub sheet: Option<String>,
    /// The text encoding of a CSV, TSV, JSON or JSON Lines file, such as
    /// `windows-1252`. Left out, the file is read as UTF-8.
    #[arg(long, value_name = "NAME")]
    pub encoding: Option<String>,
    /// Send a header of the file to the column or field it names, as
    /// `HEADER=NAME`. Repeat it for more.
    #[arg(long, value_name = "HEADER=NAME")]
    pub map: Vec<String>,
    /// Leave a column of the file out. Repeat it for more.
    #[arg(long, value_name = "HEADER")]
    pub skip: Vec<String>,
    /// The file's column whose values find each record again: a column of
    /// the table for rows, and the identifier at the source for items. With
    /// `--new-table`, it checks that no two rows of the file share a key, and
    /// it lets a run that stopped be run again against the new table, which
    /// finds the saved rows by the key.
    #[arg(long, value_name = "HEADER")]
    pub match_key: Option<String>,
    /// The file's column that holds the ids of the rows or items to change.
    #[arg(long, value_name = "HEADER")]
    pub match_id: Option<String>,
    /// How a column writes its dates and times, as `HEADER=LAYOUT`, such as
    /// `Date=DD/MM/YYYY`. A layout is made of `YYYY`, `MM`, `DD`, `HH`,
    /// `mm` and `ss`; any other character stands for itself. Repeat it for
    /// more columns.
    #[arg(long, value_name = "HEADER=LAYOUT")]
    pub date_format: Vec<String>,
    /// The time zone a date and time without one is read in, as an IANA name
    /// such as `Europe/London`.
    #[arg(long, value_name = "NAME")]
    pub time_zone: Option<String>,
    /// What a blank cell does to a record that already holds a value: `skip`
    /// leaves the value as it is, and `clear` clears it. A blank `occurred_at`
    /// cell of an item leaves its time as it is in both.
    #[arg(long, value_enum, default_value = "skip")]
    pub blanks: Blanks,
    /// Show what the import would do and save nothing. It exits with status 1
    /// when any record is refused, as a save does.
    #[arg(long)]
    pub preview: bool,
    /// Save without asking, after showing what will change. Without it, a
    /// terminal is asked; with `--json`, or with no terminal, nothing is saved.
    #[arg(long, conflicts_with = "preview")]
    pub yes: bool,
}

#[derive(Debug, Args)]
pub struct RowsImportArgs {
    /// The item id, the table name and the file, in that order. With
    /// `--new-table`, only the file.
    #[arg(
        value_names = ["ITEM", "TABLE", "FILE"],
        num_args = 1..=3,
        required = true,
        value_parser = clap::builder::NonEmptyStringValueParser::new()
    )]
    pub target: Vec<String>,
    /// Make a new table with this title, holding a column for each column of
    /// the file, and put the file's rows in it.
    #[arg(long, value_name = "TITLE", conflicts_with = "match_id")]
    pub new_table: Option<String>,
    /// The kind of a column of a new table, named by its header in the file, as `HEADER=KIND`: `string`,
    /// `number`, `integer`, `boolean`, `url`, `email`, `date` or `datetime`.
    /// Left out, a kind is chosen from the values, and a column whose values
    /// fit no other kind is `string`. Repeat it for more.
    #[arg(long, value_name = "HEADER=KIND", requires = "new_table")]
    pub kind: Vec<String>,
    #[command(flatten)]
    pub file: ImportArgs,
}

#[derive(Debug, Args)]
pub struct ItemsImportArgs {
    /// The type of the items to write.
    #[arg(long = "type", value_name = "TYPE")]
    pub type_id: String,
    /// The name of this import: 1 to 64 lowercase letters, digits, `.`, `_` or
    /// `-`. Items are written under the source `import:TYPE/NAME`, where TYPE
    /// is `--type`, and a later import finds them again by the key under that
    /// source. Two files whose keys can repeat use two names, and the same
    /// name under another type is another source.
    #[arg(long = "as", value_name = "NAME")]
    pub name: String,
    /// The file to read.
    #[arg(value_name = "FILE")]
    pub file: PathBuf,
    /// Link each item to the item a column of the file names, as
    /// `HEADER=EDGE_TYPE:TARGET`: an edge of `EDGE_TYPE` from the file's item to
    /// that one. `TARGET` says how a cell names it: `TYPE` matches the title of
    /// an item of that type, `TYPE/FIELD` matches a field, and
    /// `import:TYPE/NAME` matches the source id that import gave. A cell that
    /// matches no item, or more than one, refuses its record. A later run that
    /// names another item moves or replaces the links an import of this name
    /// wrote, and never changes others. A blank cell leaves the links as they
    /// are, and with `--blanks clear` removes the import's. The column fills a
    /// field only when `--map` also sends it to one. Repeat it for more.
    #[arg(long, value_name = "HEADER=EDGE_TYPE:TARGET")]
    pub link: Vec<String>,
    #[command(flatten)]
    pub options: ImportArgs,
}

#[derive(Debug, Args)]
pub struct ExportOptions {
    /// The file's format: `csv`, `tsv`, `json` or `jsonl`. Left out, the
    /// extension of `--output` names it, and a CSV file is written otherwise.
    #[arg(long, value_enum)]
    pub format: Option<ExportFormat>,
    /// Write the file here, which takes the place of a file already there
    /// only once the whole file has arrived. Left out, the file goes to
    /// standard output and the report to standard error.
    #[arg(long, value_name = "PATH")]
    pub output: Option<PathBuf>,
    /// Put an apostrophe before each text cell a spreadsheet would read as a
    /// formula (one that starts with `=`, `+`, `-`, `@`, a tab or a carriage
    /// return), in a CSV or TSV file. An import of the file keeps the
    /// apostrophe.
    #[arg(long)]
    pub guard_formulas: bool,
}

#[derive(Debug, Args)]
pub struct RowsExportArgs {
    /// The item id.
    #[arg(value_name = "ID")]
    pub item: String,
    /// The table name.
    pub table: String,
    #[command(flatten)]
    pub options: ExportOptions,
}

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("selection").required(true).multiple(true).args(["type_id", "filter", "view"])))]
pub struct ItemsExportArgs {
    /// The type of the items to write: the columns are its fields. Items of
    /// its subtypes are left out and counted.
    #[arg(long = "type", value_name = "TYPE")]
    pub type_id: Option<String>,
    /// Only the items a property filter in the server's filter grammar
    /// selects.
    #[arg(long, value_name = "FILTER")]
    pub filter: Option<String>,
    /// An IANA time zone, such as `Europe/Paris`, for dates relative to today
    /// in the filter or the view's filter, such as `today-7`. This computer's
    /// own zone if not given, not UTC, so a script that needs the same day
    /// everywhere names one, such as `--time-zone UTC`.
    #[arg(long, value_name = "ZONE")]
    pub time_zone: Option<String>,
    /// Only the items a saved view lists, in its order.
    #[arg(long, value_name = "ID", conflicts_with_all = ["type_id", "filter"])]
    pub view: Option<String>,
    #[command(flatten)]
    pub options: ExportOptions,
}

pub fn path_piece(name: &str, what: &str) -> Result<(), CliError> {
    let fits = !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte));
    if fits {
        Ok(())
    } else {
        Err(CliError::Usage(format!(
            "{what} \"{name}\" is not one: it holds letters, digits, hyphens, underscores and points only"
        )))
    }
}

fn pairs(
    values: &[String],
    flag: &str,
    shape: &str,
    at_last: bool,
) -> Result<BTreeMap<String, String>, CliError> {
    let mut found = BTreeMap::new();
    for value in values {
        let split = if at_last {
            value.rsplit_once('=')
        } else {
            value.split_once('=')
        };
        let Some((name, rest)) = split.filter(|(name, rest)| !name.is_empty() && !rest.is_empty())
        else {
            return Err(CliError::Usage(format!(
                "{flag} takes {shape}, and \"{value}\" is not"
            )));
        };
        if found.insert(name.to_string(), rest.to_string()).is_some() {
            return Err(CliError::Usage(format!(
                "{flag} names \"{name}\" more than once"
            )));
        }
    }
    Ok(found)
}

impl ImportArgs {
    /// What the import asks of the server beside its file and its target. A pair that names a header twice, or is not a pair, is a usage error here.
    pub fn fields(&self, kinds: &[String]) -> Result<Map<String, Value>, CliError> {
        // A header can hold an equals sign, a field name cannot.
        let map = pairs(&self.map, "--map", "HEADER=NAME", true)?;
        let kinds = pairs(kinds, "--kind", "HEADER=KIND", true)?;
        // A layout can hold an equals sign, a header is taken up to the first.
        let layouts = pairs(&self.date_format, "--date-format", "HEADER=LAYOUT", false)?;
        let mut fields = Map::new();
        let mut put = |name: &str, value: Value| {
            fields.insert(name.to_string(), value);
        };
        if !map.is_empty() {
            put("map", json!(map));
        }
        if !self.skip.is_empty() {
            put("skip", json!(self.skip));
        }
        if let Some(key) = &self.match_key {
            put("match_key", json!(key));
        }
        if let Some(id) = &self.match_id {
            put("match_id", json!(id));
        }
        if !kinds.is_empty() {
            put("kinds", json!(kinds));
        }
        if self.blanks == Blanks::Clear {
            put("blanks", json!("clear"));
        }
        if !layouts.is_empty() {
            put("date_formats", json!(layouts));
        }
        if let Some(zone) = &self.time_zone {
            put("time_zone", json!(zone));
        }
        if let Some(sheet) = &self.sheet {
            put("sheet", json!(sheet));
        }
        if let Some(encoding) = &self.encoding {
            put("encoding", json!(encoding));
        }
        Ok(fields)
    }

    /// The format from `--format` or the file's extension, with the options that only one kind of file takes.
    pub fn format_of(&self, path: &Path) -> Result<FileFormat, CliError> {
        let format = match self.format {
            Some(format) => format,
            None => path
                .extension()
                .and_then(|extension| extension.to_str())
                .and_then(FileFormat::of_extension)
                .ok_or_else(|| {
                    CliError::Usage(format!(
                        "the format of {} cannot be told from its name: give --format csv, tsv, json, jsonl or xlsx",
                        path.display()
                    ))
                })?,
        };
        let workbook = format == FileFormat::Xlsx;
        if self.sheet.is_some() && !workbook {
            return Err(CliError::Usage(format!(
                "--sheet names a sheet of a workbook, and {} is read as {}",
                path.display(),
                format.word()
            )));
        }
        if self.encoding.is_some() && workbook {
            return Err(CliError::Usage(format!(
                "--encoding is for a text file, and {} is a workbook, which holds its own text",
                path.display()
            )));
        }
        Ok(format)
    }
}

/// The format word sent to the server: the flag, then the extension of `--output`, then CSV. A workbook's extension is sent as it is, for the server to refuse.
pub fn export_format(chosen: Option<ExportFormat>, output: Option<&Path>) -> &'static str {
    if let Some(chosen) = chosen {
        return chosen.word();
    }
    output
        .and_then(Path::extension)
        .and_then(|extension| extension.to_str())
        .and_then(FileFormat::of_extension)
        .map_or("csv", FileFormat::word)
}
