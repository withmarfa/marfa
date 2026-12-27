use crate::sheet::{Position, shown};

fn too_much_kept(limit: u64, shared: bool) -> String {
    if shared {
        format!(
            "The import and the previews that are open would hold more than {limit} bytes in memory between them. Confirm or cancel those previews first, or split the file into smaller ones."
        )
    } else {
        format!(
            "The import would hold more than {limit} bytes in memory. Split the file into smaller ones."
        )
    }
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum Refusal {
    #[error(
        "The file is {bytes} bytes, and an import takes at most {limit}. Split it into smaller files."
    )]
    FileTooLarge { bytes: u64, limit: u64 },
    #[error(
        "The file holds more than {limit} records, and an import takes at most that many. Split it into smaller files."
    )]
    TooManyRecords { limit: usize },
    #[error("The file has no header row. The first row must name each column.")]
    NoHeader,
    #[error(
        "The encoding \"{0}\" is not one Marfa knows. Name one such as utf-8, utf-16le or windows-1252."
    )]
    UnknownEncoding(String),
    #[error(
        "The file starts with a {found} byte order mark, but the encoding is {named}. Leave the encoding out, or name {found}."
    )]
    EncodingMismatch { found: String, named: String },
    #[error(
        "The file is not valid {encoding}{at}. Name the encoding the file was saved in, such as windows-1252."
    )]
    InvalidText { encoding: String, at: String },
    #[error("{0}")]
    Malformed(String),
    #[error(
        "The file has more than {limit} columns, and an import takes at most that many. Delete the columns you do not need, or split the file."
    )]
    TooManyColumns { limit: usize },
    #[error(
        "Column {column} has an empty header. Name every column in the first row, or delete the empty column."
    )]
    EmptyHeader { column: usize },
    #[error(
        "The header \"{}\" appears in columns {first} and {second}. Rename one of them so each column has its own name.",
        shown(header)
    )]
    RepeatedHeader {
        header: String,
        first: usize,
        second: usize,
    },
    #[error("The JSON file must be a list of objects, one for each record. {0}")]
    NotRecords(String),
    #[error(
        "The workbook inflates past {limit} bytes, which an import does not open. Save the sheet you need as CSV."
    )]
    WorkbookTooBig { limit: u64 },
    #[error(
        "The workbook's styles, shared texts, sheets and names would take more than {limit} bytes of memory, which an import does not open. Save the sheet you need as CSV."
    )]
    WorkbookTooMuchToOpen { limit: u64 },
    #[error(
        "A cell, a tag or a name in the workbook is longer than {limit} bytes, which an import does not read. Shorten it, or save the sheet you need as CSV."
    )]
    WorkbookPieceTooLong { limit: u64 },
    #[error(
        "The workbook holds more than {limit} parts, which an import does not open. Save the sheet you need as CSV."
    )]
    WorkbookTooManyParts { limit: usize },
    #[error(
        "The file holds more than {limit} cells, counting the empty ones a row is padded with, and an import takes at most that many. Split it into smaller files."
    )]
    TooManyCells { limit: usize },
    #[error(
        "The file's cells and the values in their JSON lists and objects come to more than {limit}, and an import takes at most that many. Split it into smaller files."
    )]
    TooManyValues { limit: usize },
    #[error(
        "The sheet's array formulas cover more than {limit} cells between them, and an import takes at most that many. Open the workbook, copy the sheet's values without their formulas, and try again."
    )]
    TooManyArrayCells { limit: usize },
    #[error(
        "The file's text comes to more than {limit} bytes once every cell holds its own copy, and an import takes at most that much. Split it into smaller files."
    )]
    TooMuchText { limit: u64 },
    #[error("{}", too_much_kept(*limit, *shared))]
    TooMuchKept { limit: u64, shared: bool },
    #[error("The workbook is protected by a password. Remove the password and try again.")]
    Encrypted,
    #[error(
        "The workbook has several sheets ({names}). Name the one to import with a sheet option."
    )]
    SheetNeeded { names: String },
    #[error(
        "The workbook has no sheet named \"{}\". Its sheets are: {names}.",
        shown(name)
    )]
    NoSuchSheet { name: String, names: String },
    #[error("The workbook has no sheet with cells in it.")]
    NoSheets,
    #[error(
        "The file could not be read safely, so nothing was imported. Save it again from the program that made it, or as CSV."
    )]
    ReaderFault,
    #[error("The read was stopped before the end of the file.")]
    Stopped,
    #[error("\"{0}\" is not a time zone name. Use an IANA name such as Europe/London.")]
    UnknownTimeZone(String),
    #[error("The date format \"{format}\" {why}")]
    DateFormat { format: String, why: String },
    #[error("{0}")]
    Choice(String),
    #[error("{0}")]
    Export(String),
}

impl Refusal {
    pub(crate) fn at(position: Position, message: impl std::fmt::Display) -> Refusal {
        Refusal::Malformed(format!("At {position}: {message}"))
    }
}

impl Refusal {
    pub fn code(&self) -> &'static str {
        match self {
            Refusal::FileTooLarge { .. } => "file_too_large",
            Refusal::TooManyRecords { .. } => "too_many_records",
            Refusal::NoHeader => "no_header",
            Refusal::UnknownEncoding(_) => "unknown_encoding",
            Refusal::EncodingMismatch { .. } => "encoding_mismatch",
            Refusal::InvalidText { .. } => "invalid_text",
            Refusal::Malformed(_) => "malformed_file",
            Refusal::TooManyColumns { .. } => "too_many_columns",
            Refusal::EmptyHeader { .. } => "empty_header",
            Refusal::RepeatedHeader { .. } => "repeated_header",
            Refusal::NotRecords(_) => "not_records",
            Refusal::WorkbookTooBig { .. }
            | Refusal::WorkbookTooMuchToOpen { .. }
            | Refusal::WorkbookPieceTooLong { .. } => "workbook_too_big",
            Refusal::WorkbookTooManyParts { .. } => "workbook_too_many_parts",
            Refusal::TooManyCells { .. }
            | Refusal::TooManyValues { .. }
            | Refusal::TooManyArrayCells { .. } => "too_many_cells",
            Refusal::TooMuchText { .. } | Refusal::TooMuchKept { .. } => "too_much_text",
            Refusal::Encrypted => "encrypted_workbook",
            Refusal::SheetNeeded { .. } => "sheet_needed",
            Refusal::NoSuchSheet { .. } => "no_such_sheet",
            Refusal::NoSheets => "no_sheets",
            Refusal::ReaderFault => "unreadable_file",
            Refusal::Stopped => "read_stopped",
            Refusal::UnknownTimeZone(_) => "unknown_time_zone",
            Refusal::DateFormat { .. } => "invalid_date_format",
            Refusal::Choice(_) => "invalid_choice",
            Refusal::Export(_) => "export_failed",
        }
    }
}
