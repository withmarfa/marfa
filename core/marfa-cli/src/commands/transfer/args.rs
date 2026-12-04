use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use clap::{ArgGroup, Args, ValueEnum};
use marfa_transfer::read::{self, Format, Limits, ReadOptions};
use marfa_transfer::{Formats, Options, Refusal, Sheet};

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
    fn format(self) -> Format {
        match self {
            FileFormat::Csv => Format::Csv,
            FileFormat::Tsv => Format::Tsv,
            FileFormat::Json => Format::Json,
            FileFormat::Jsonl => Format::JsonLines,
            FileFormat::Xlsx => Format::Xlsx,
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
    pub fn format(self) -> Format {
        match self {
            ExportFormat::Csv => Format::Csv,
            ExportFormat::Tsv => Format::Tsv,
            ExportFormat::Json => Format::Json,
            ExportFormat::Jsonl => Format::JsonLines,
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
    /// only once every record has been read. Left out, the file goes to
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

pub fn refused(refusal: Refusal) -> CliError {
    CliError::Invalid(refusal.to_string())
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
    pub fn options(&self, name: &str, kinds: &[String]) -> Result<Options, CliError> {
        // A header can hold an equals sign, a field name cannot.
        let map = pairs(&self.map, "--map", "HEADER=NAME", true)?;
        let kinds = pairs(kinds, "--kind", "HEADER=KIND", true)?;
        // A layout can hold an equals sign, a header is taken up to the first.
        let layouts = pairs(&self.date_format, "--date-format", "HEADER=LAYOUT", false)?;
        Ok(Options {
            name: name.to_string(),
            map,
            skip: self.skip.clone(),
            key: self.match_key.clone(),
            match_id: self.match_id.clone(),
            kinds,
            clear: self.blanks == Blanks::Clear,
            formats: Formats {
                date_format: None,
                column_date_formats: layouts,
                time_zone: self.time_zone.clone(),
            },
            links: Vec::new(),
        })
    }

    /// Refuses a file past the limits before it is read into memory.
    pub fn sheet(&self, path: &Path) -> Result<Sheet, CliError> {
        let format = match self.format {
            Some(format) => format.format(),
            None => path
                .extension()
                .and_then(|extension| extension.to_str())
                .and_then(|extension| Format::from_extension(&extension.to_ascii_lowercase()))
                .ok_or_else(|| {
                    CliError::Usage(format!(
                        "the format of {} cannot be told from its name: give --format csv, tsv, json, jsonl or xlsx",
                        path.display()
                    ))
                })?,
        };
        let workbook = format == Format::Xlsx;
        if self.sheet.is_some() && !workbook {
            return Err(CliError::Usage(format!(
                "--sheet names a sheet of a workbook, and {} is read as {}",
                path.display(),
                format.name()
            )));
        }
        if self.encoding.is_some() && workbook {
            return Err(CliError::Usage(format!(
                "--encoding is for a text file, and {} is a workbook, which holds its own text",
                path.display()
            )));
        }
        let limits = Limits::default();
        let cannot = |error: std::io::Error| {
            CliError::Invalid(format!("cannot read {}: {error}", path.display()))
        };
        let length = std::fs::metadata(path).map_err(cannot)?.len();
        limits.check_size(length).map_err(refused)?;
        let bytes = std::fs::read(path).map_err(cannot)?;
        read::read(
            &bytes,
            format,
            &ReadOptions {
                encoding: self.encoding.clone(),
                sheet: self.sheet.clone(),
                limits,
            },
        )
        .map_err(refused)
    }
}

pub fn export_format(
    chosen: Option<ExportFormat>,
    output: Option<&Path>,
) -> Result<Format, CliError> {
    if let Some(chosen) = chosen {
        return Ok(chosen.format());
    }
    let named = output
        .and_then(Path::extension)
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    Ok(match named {
        Some(extension) => Format::from_extension(&extension).unwrap_or(Format::Csv),
        None => Format::Csv,
    })
}
