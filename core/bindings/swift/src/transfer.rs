//! Import and export of table rows and items. `marfa-transfer` plans the work
//! and does no I/O of its own: it says which request to make next and is
//! given the answer, so the app sends every request with its own credential.
//!
//! Request and answer bodies cross as JSON text, because the app only sends
//! and receives them and an item page can be 15 MiB. What an app reads and
//! shows (columns, values, the preview) crosses as typed values.

use std::sync::{Arc, Mutex, MutexGuard};

use marfa_transfer as transfer;
use marfa_transfer::read::{Format, Limits, ReadOptions};
use serde_json::Value;

use crate::guard::{Faulted, guarded};
use crate::{JsonObject, JsonValue, MarfaError};

impl From<transfer::Refusal> for MarfaError {
    fn from(refusal: transfer::Refusal) -> Self {
        MarfaError::Invalid {
            message: refusal.to_string(),
        }
    }
}

/// The formats an import reads. An export writes every one but `Xlsx`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TransferFormat {
    Csv,
    Tsv,
    Json,
    JsonLines,
    Xlsx,
}

impl From<TransferFormat> for Format {
    fn from(format: TransferFormat) -> Self {
        match format {
            TransferFormat::Csv => Format::Csv,
            TransferFormat::Tsv => Format::Tsv,
            TransferFormat::Json => Format::Json,
            TransferFormat::JsonLines => Format::JsonLines,
            TransferFormat::Xlsx => Format::Xlsx,
        }
    }
}

impl From<Format> for TransferFormat {
    fn from(format: Format) -> Self {
        match format {
            Format::Csv => TransferFormat::Csv,
            Format::Tsv => TransferFormat::Tsv,
            Format::Json => TransferFormat::Json,
            Format::JsonLines => TransferFormat::JsonLines,
            Format::Xlsx => TransferFormat::Xlsx,
        }
    }
}

// unguarded: a lookup in a table of extensions, with no error in its answer to carry a fault.
#[uniffi::export]
pub fn transfer_format_for_extension(extension: String) -> Option<TransferFormat> {
    Format::from_extension(&extension).map(Into::into)
}

guarded! {
    /// The sheets of a workbook, so the app can ask which one to import.
    pub fn workbook_sheet_names(bytes: Vec<u8>) -> Result<Vec<String>, MarfaError> {
        Ok(transfer::read::sheet_names(&bytes, &Limits::default())?)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FileReadOptions {
    /// The text encoding of a delimited or JSON file, such as `windows-1252`. UTF-8 where `nil`; a byte order mark is read past.
    #[uniffi(default = None)]
    pub encoding: Option<String>,
    /// The sheet of a workbook that has several.
    #[uniffi(default = None)]
    pub sheet: Option<String>,
}

/// What a file holds, for the app to show before it asks what to do with it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SheetSummary {
    /// The sheet's name, for a workbook.
    pub sheet: Option<String>,
    pub headers: Vec<String>,
    pub records: u64,
}

/// A file read once, to be planned as an import more than once as the person changes the matches.
#[derive(uniffi::Object)]
pub struct TransferFile {
    sheet: transfer::Sheet,
}

guarded! {
    #[uniffi::export]
    impl TransferFile {
        /// Refuses a file past the size limits, with no header row, with an empty or repeated header, or not valid in its encoding. A workbook with several sheets needs `options.sheet`.
        #[uniffi::constructor(default(options = None))]
        pub fn read(
            bytes: Vec<u8>,
            format: TransferFormat,
            options: Option<FileReadOptions>,
        ) -> Result<Arc<Self>, MarfaError> {
            let options = options.unwrap_or_default();
            let read = ReadOptions {
                encoding: options.encoding,
                sheet: options.sheet,
                limits: Limits::default(),
            };
            Ok(Arc::new(TransferFile {
                sheet: transfer::read::read(&bytes, format.into(), &read)?,
            }))
        }

        /// Reads every record against the target and the person's choices. A choice that cannot work, or a header no field matches, is refused whole; a record that cannot be written is refused alone and shows in the preview. With `apply` false the machine only previews.
        pub fn begin_import(
            &self,
            target: ImportTarget,
            options: ImportOptions,
            apply: bool,
        ) -> Result<Arc<ImportMachine>, MarfaError> {
            let import = transfer::Import::new(self.sheet.clone(), target.try_into()?, options.into())?;
            let routing = import
                .routing()
                .into_iter()
                .map(|(header, to)| ColumnRoute {
                    header: header.into(),
                    to: to.map(Into::into),
                })
                .collect();
            let date_hints = import
                .column_hints()
                .iter()
                .map(|hint| DateColumnHint {
                    header: hint.header.clone(),
                    column: hint.column.clone(),
                    layouts: hint.layouts.clone(),
                })
                .collect();
            Ok(Arc::new(ImportMachine {
                routing,
                new_columns: import.new_columns().cloned().map(JsonObject::from),
                date_hints,
                machine: Mutex::new(transfer::Machine::new(import, apply)),
            }))
        }
    }
}

// unguarded: returns what the object holds.
#[uniffi::export]
impl TransferFile {
    pub fn summary(&self) -> SheetSummary {
        SheetSummary {
            sheet: self.sheet.name.clone(),
            headers: self.sheet.headers.clone(),
            records: self.sheet.records.len() as u64,
        }
    }
}

/// Where an import writes. Each definition is the object the server serves: a table's `columns`, or a type's `fields`.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum ImportTarget {
    /// The rows of a table that an item holds.
    Rows {
        item_id: String,
        table: String,
        columns: JsonObject,
    },
    /// Items of an existing type. An import never makes a type.
    Items { type_id: String, fields: JsonObject },
    /// A `core.table` made for the file. `ImportMachine::new_columns` proposes its columns.
    NewTable { title: String },
}

impl TryFrom<ImportTarget> for transfer::Target {
    type Error = MarfaError;

    fn try_from(target: ImportTarget) -> Result<Self, MarfaError> {
        Ok(match target {
            ImportTarget::Rows {
                item_id,
                table,
                columns,
            } => transfer::Target::Rows {
                item: item_id,
                table,
                columns: columns.into_map()?,
            },
            ImportTarget::Items { type_id, fields } => transfer::Target::Items {
                type_id,
                fields: fields.into_map()?,
            },
            ImportTarget::NewTable { title } => transfer::Target::NewTable { title },
        })
    }
}

/// Sends a header of the file to a column or field.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ColumnMapping {
    pub header: String,
    pub to: String,
}

/// The kind a new table's column has, over the kind its values fit.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ColumnKind {
    pub column: String,
    pub kind: String,
}

/// The layout of one header's dates, such as `DD/MM/YYYY`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ColumnDateFormat {
    pub header: String,
    pub format: String,
}

/// What the person chose beyond the file and the target. Nothing is guessed: a date such as 03/04/2026 is refused until a layout is given.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct ImportOptions {
    /// Names the import. Required for items, which are written under the source `import:<type>/<name>`.
    #[uniffi(default = "")]
    pub name: String,
    #[uniffi(default = [])]
    pub mapping: Vec<ColumnMapping>,
    /// Headers left out.
    #[uniffi(default = [])]
    pub skip: Vec<String>,
    /// The header whose values find the row or item a record is for.
    #[uniffi(default = None)]
    pub match_key: Option<String>,
    /// The header of Marfa row or item ids, to match on instead of a key.
    #[uniffi(default = None)]
    pub match_id: Option<String>,
    #[uniffi(default = [])]
    pub kinds: Vec<ColumnKind>,
    /// A blank cell clears the value it maps to. Otherwise it changes nothing.
    #[uniffi(default = false)]
    pub clear_blanks: bool,
    /// The layout of dates in text, for every column without its own.
    #[uniffi(default = None)]
    pub date_format: Option<String>,
    #[uniffi(default = [])]
    pub column_date_formats: Vec<ColumnDateFormat>,
    /// The IANA zone of times written without an offset, such as `Europe/London`.
    #[uniffi(default = None)]
    pub time_zone: Option<String>,
}

impl From<ImportOptions> for transfer::Options {
    fn from(options: ImportOptions) -> Self {
        transfer::Options {
            name: options.name,
            map: options
                .mapping
                .into_iter()
                .map(|mapping| (mapping.header, mapping.to))
                .collect(),
            skip: options.skip,
            key: options.match_key,
            match_id: options.match_id,
            kinds: options
                .kinds
                .into_iter()
                .map(|kind| (kind.column, kind.kind))
                .collect(),
            clear: options.clear_blanks,
            formats: transfer::Formats {
                date_format: options.date_format,
                column_date_formats: options
                    .column_date_formats
                    .into_iter()
                    .map(|format| (format.header, format.format))
                    .collect(),
                time_zone: options.time_zone,
            },
            links: Vec::new(),
        }
    }
}

/// A column of a new table proposed as text whose every value reads as a date.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DateColumnHint {
    /// The column's header in the file.
    pub header: String,
    /// The name the column has in the new table.
    pub column: String,
    /// The layouts every value fits, such as `DD/MM/YYYY`: one where only one fits, several where the file does not say which.
    pub layouts: Vec<String>,
}

/// Where a header goes. `to` is `nil` where it is not imported.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ColumnRoute {
    pub header: String,
    pub to: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TransferMethod {
    Get,
    Post,
    Patch,
    Delete,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QueryParameter {
    pub name: String,
    pub value: String,
}

/// A request for the app to send to the instance's API, with its own credential.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TransferRequest {
    pub method: TransferMethod,
    /// From the API root, such as `/items/bulk`.
    pub path: String,
    pub query: Vec<QueryParameter>,
    /// JSON text, sent as it stands.
    pub body: Option<String>,
    /// Sent as the `Idempotency-Key` header.
    pub idempotency_key: Option<String>,
    /// Wait this long before sending, after Marfa asked for time.
    pub delay_seconds: u64,
}

/// What came of a request.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum TransferAnswer {
    /// Any answer, a refusal included. A body that is not JSON, such as a gateway's page, is given as its text.
    Reply {
        status: u16,
        body: String,
        /// The seconds of the `Retry-After` header.
        retry_after_seconds: Option<u64>,
    },
    /// No answer came once the request may have left: a dropped connection, a timeout or a cancel while it was in flight. The write may or may not have happened, and the machine reads Marfa to find out. A failure before the request left is not this: stop the import with `interrupt_unsent`.
    Lost,
}

impl TransferAnswer {
    fn into_answer(self) -> transfer::Answer {
        match self {
            TransferAnswer::Reply {
                status,
                body,
                retry_after_seconds,
            } => transfer::Answer::Reply {
                status,
                body: serde_json::from_str(&body).unwrap_or(Value::String(body)),
                retry_after: retry_after_seconds,
            },
            TransferAnswer::Lost => transfer::Answer::Lost,
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum TransferStep {
    /// Send it, and give the machine its answer.
    Send {
        request: TransferRequest,
    },
    Done {
        report: TransferReport,
    },
}

fn step_of(step: transfer::Step) -> Result<TransferStep, MarfaError> {
    Ok(match step {
        transfer::Step::Send(request) => TransferStep::Send {
            request: TransferRequest {
                method: match request.method {
                    transfer::Method::Get => TransferMethod::Get,
                    transfer::Method::Post => TransferMethod::Post,
                    transfer::Method::Patch => TransferMethod::Patch,
                    transfer::Method::Delete => TransferMethod::Delete,
                },
                path: request.path,
                query: request
                    .query
                    .into_iter()
                    .map(|(name, value)| QueryParameter { name, value })
                    .collect(),
                body: request
                    .body
                    .map(|body| serde_json::to_string(&body))
                    .transpose()
                    // The machine has moved, so a step the app never sees is a fault, not a refusal it could retry.
                    .map_err(|_| MarfaError::faulted())?,
                idempotency_key: request.idempotency_key,
                delay_seconds: request.delay_secs,
            },
        },
        transfer::Step::Done(report) => TransferStep::Done {
            report: (*report).into(),
        },
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RecordPlace {
    /// A line of a delimited or JSON Lines file, from 1.
    Line { number: u64 },
    /// A row of a sheet, as the sheet numbers it.
    Row { number: u64 },
    /// The place of an object in a JSON list, from 1.
    Record { number: u64 },
}

impl From<transfer::Position> for RecordPlace {
    fn from(position: transfer::Position) -> Self {
        match position {
            transfer::Position::Line(number) => RecordPlace::Line { number },
            transfer::Position::Row(number) => RecordPlace::Row { number },
            transfer::Position::Record(number) => RecordPlace::Record { number },
        }
    }
}

/// Why a cell or a record is refused, in a sentence that says what to do.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RefusalReason {
    /// The file's header of the cell, where a cell is at fault.
    pub header: Option<String>,
    /// The column or field the cell goes to.
    pub column: Option<String>,
    pub message: String,
}

impl From<transfer::Reason> for RefusalReason {
    fn from(reason: transfer::Reason) -> Self {
        RefusalReason {
            header: reason.header,
            column: reason.column,
            message: reason.message,
        }
    }
}

/// A value an import would change: what Marfa holds and what the file says.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FieldChange {
    pub field: String,
    pub current: JsonValue,
    pub file: JsonValue,
}

#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum PreviewOutcome {
    New,
    Changed { changes: Vec<FieldChange> },
    Unchanged,
    Refused { reasons: Vec<RefusalReason> },
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PreviewedRecord {
    pub place: RecordPlace,
    /// The value that found the record, where there is a key.
    pub key: Option<String>,
    pub outcome: PreviewOutcome,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct PreviewCounts {
    pub new: u64,
    pub changed: u64,
    pub unchanged: u64,
    pub refused: u64,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TransferPreview {
    pub counts: PreviewCounts,
    pub records: Vec<PreviewedRecord>,
    /// The first new records, up to five, with the values the file gives them.
    pub samples: Vec<PreviewSample>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PreviewSample {
    pub place: RecordPlace,
    pub key: Option<String>,
    /// By column or field.
    pub values: JsonObject,
}

impl From<transfer::Preview> for TransferPreview {
    fn from(preview: transfer::Preview) -> Self {
        let counts = preview.counts();
        TransferPreview {
            counts: PreviewCounts {
                new: counts.new as u64,
                changed: counts.changed as u64,
                unchanged: counts.unchanged as u64,
                refused: counts.refused as u64,
            },
            samples: preview
                .samples
                .into_iter()
                .map(|sample| PreviewSample {
                    place: sample.position.into(),
                    key: sample.key,
                    values: sample.values.into(),
                })
                .collect(),
            records: preview
                .records
                .into_iter()
                .map(|record| PreviewedRecord {
                    place: record.position.into(),
                    key: record.key,
                    outcome: match record.outcome {
                        transfer::Outcome::New => PreviewOutcome::New,
                        transfer::Outcome::Changed(changes) => PreviewOutcome::Changed {
                            changes: changes
                                .into_iter()
                                .map(|change| FieldChange {
                                    field: change.field,
                                    current: change.current.into(),
                                    file: change.file.into(),
                                })
                                .collect(),
                        },
                        transfer::Outcome::Unchanged => PreviewOutcome::Unchanged,
                        transfer::Outcome::Refused(reasons) => PreviewOutcome::Refused {
                            reasons: reasons.into_iter().map(Into::into).collect(),
                        },
                    },
                })
                .collect(),
        }
    }
}

/// A record the import did not write, and why.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct UnwrittenRecord {
    pub place: RecordPlace,
    pub key: Option<String>,
    pub note: String,
}

impl From<transfer::Mark> for UnwrittenRecord {
    fn from(mark: transfer::Mark) -> Self {
        UnwrittenRecord {
            place: mark.position.into(),
            key: mark.key,
            note: mark.note,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RefusedRecord {
    pub place: RecordPlace,
    pub reasons: Vec<RefusalReason>,
}

/// An item the import changed, with its versions before and after.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChangedItem {
    pub id: String,
    /// The version the import read and wrote over.
    pub before: Option<u64>,
    /// The version Marfa held when the import last read it, which can include a later edit by someone else.
    pub after: Option<u64>,
}

/// What undoing an import needs.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TransferUndo {
    /// The row batches that were written, in order sent. Each is undone as one.
    pub row_batches: Vec<String>,
    /// The new items, which can go to the bin.
    pub created_items: Vec<String>,
    /// The items that changed, whose earlier versions Marfa keeps.
    pub changed_items: Vec<ChangedItem>,
}

/// What an import did, true at any point it stopped: every record is in exactly one place.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TransferReport {
    pub created: u64,
    pub updated: u64,
    /// Records that already held what the file says.
    pub unchanged: u64,
    pub refused: Vec<RefusedRecord>,
    /// Records whose row or item changed after the preview, left as they are.
    pub changed_since_preview: Vec<UnwrittenRecord>,
    /// Records Marfa refused when they were sent.
    pub failed: Vec<UnwrittenRecord>,
    /// Records sent whose outcome is not known and could not be read.
    pub unsettled: Vec<UnwrittenRecord>,
    /// Records never sent.
    pub not_attempted: u64,
    /// Why the import stopped before the end.
    pub stopped: Option<String>,
    /// The id of the table made for the file.
    pub table: Option<String>,
    /// The id of a table the import tried to make where no answer says whether it was made. It may exist, and nothing is known to be saved in it. Never set with `table`.
    pub table_maybe: Option<String>,
    /// Every record written or already held, and nothing refused, failed or left.
    pub complete: bool,
    pub undo: TransferUndo,
}

impl From<transfer::Report> for TransferReport {
    fn from(report: transfer::Report) -> Self {
        TransferReport {
            complete: report.complete(),
            created: report.created as u64,
            updated: report.updated as u64,
            unchanged: report.unchanged as u64,
            refused: report
                .refused
                .into_iter()
                .map(|rejected| RefusedRecord {
                    place: rejected.position.into(),
                    reasons: rejected.reasons.into_iter().map(Into::into).collect(),
                })
                .collect(),
            changed_since_preview: report
                .changed_since_preview
                .into_iter()
                .map(Into::into)
                .collect(),
            failed: report.failed.into_iter().map(Into::into).collect(),
            unsettled: report.unsettled.into_iter().map(Into::into).collect(),
            not_attempted: report.not_attempted as u64,
            stopped: report.stopped,
            table: report.table,
            table_maybe: report.table_maybe,
            undo: TransferUndo {
                row_batches: report.undo.row_batches,
                created_items: report.undo.created_items,
                changed_items: report
                    .undo
                    .changed_items
                    .into_iter()
                    .map(|item| ChangedItem {
                        id: item.id,
                        before: item.before,
                        after: item.after,
                    })
                    .collect(),
            },
        }
    }
}

/// One import as steps: `start` gives the first request, each answer gives the next, and the last step is the report. Calls go one at a time. After a `Fault`, treat any write already sent as unknown and check Marfa before importing again.
#[derive(uniffi::Object)]
pub struct ImportMachine {
    routing: Vec<ColumnRoute>,
    new_columns: Option<JsonObject>,
    date_hints: Vec<DateColumnHint>,
    machine: Mutex<transfer::Machine>,
}

impl ImportMachine {
    /// A panic in an earlier call leaves the machine in a state no report can describe truly.
    fn machine(&self) -> Result<MutexGuard<'_, transfer::Machine>, MarfaError> {
        self.machine.lock().map_err(|_| MarfaError::faulted())
    }
}

guarded! {
    #[uniffi::export]
    impl ImportMachine {
        /// The first step. Called again, it gives the step already handed out and sends nothing new, so a repeat call cannot send a write twice.
        pub fn start(&self) -> Result<TransferStep, MarfaError> {
            step_of(self.machine()?.start())
        }

        pub fn feed(&self, answer: TransferAnswer) -> Result<TransferStep, MarfaError> {
            step_of(self.machine()?.feed(answer.into_answer()))
        }

        /// After a preview step ended in `Done`, saves what the preview showed, on the state it read: a record that changed since is left as it is and reported. Does nothing where the machine already saves or the preview stopped.
        pub fn confirm(&self) -> Result<TransferStep, MarfaError> {
            step_of(self.machine()?.confirm())
        }

        /// Ends the import when the app will send nothing more and the request of the last step may have been sent: the person cancels while it is waiting for its answer, or the app gives up on it. What was answered stands. A write or a table made in that request stays unsettled, and the table is reported in `table_maybe`, because Marfa may have saved it. Any other record never sent is `not_attempted`. It needs no `feed(Lost)` first.
        pub fn interrupt(&self, message: String) -> Result<TransferReport, MarfaError> {
            Ok(self.machine()?.interrupt(message).into())
        }

        /// Ends the import when the app holds the request of the last step unsent: the person cancels between two requests, or the app failed before the request left (no network, a connection that could not open, a missing credential). What was answered stands, and the records of that request are `not_attempted`. Only a write whose earlier send may still be saved stays unsettled. Never call it for a request that may have left.
        pub fn interrupt_unsent(&self, message: String) -> Result<TransferReport, MarfaError> {
            Ok(self.machine()?.interrupt_unsent(message).into())
        }

        /// What has happened so far.
        pub fn report(&self) -> Result<TransferReport, MarfaError> {
            Ok(self.machine()?.report().into())
        }

        /// What the import would do, once the first read has finished: `nil` before then.
        pub fn preview(&self) -> Result<Option<TransferPreview>, MarfaError> {
            Ok(self.machine()?.report().preview.map(Into::into))
        }
    }
}

// unguarded: returns what the object holds.
#[uniffi::export]
impl ImportMachine {
    pub fn routing(&self) -> Vec<ColumnRoute> {
        self.routing.clone()
    }

    /// For a new table, the columns the import proposes: names fitted to the grammar and the kind every value fits. Change a kind with `ImportOptions.kinds`.
    pub fn new_columns(&self) -> Option<JsonObject> {
        self.new_columns.clone()
    }

    /// For a new table, each column proposed as text whose every value reads as a date, with the layouts that fit. To make one a date column, set its kind to `date` in `ImportOptions.kinds` and give the layout in `date_format` or `column_date_formats`.
    pub fn column_hints(&self) -> Vec<DateColumnHint> {
        self.date_hints.clone()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Record)]
pub struct ExportOptions {
    /// Puts `'` in front of each text cell a spreadsheet may run as a formula, in CSV and TSV only: JSON and JSON Lines refuse it. The cell is changed, and `ExportCounts.guarded` counts them.
    #[uniffi(default = false)]
    pub guard_formulas: bool,
    /// Starts a CSV or TSV file with a UTF-8 byte order mark, which Excel needs to read accents. JSON and JSON Lines refuse it.
    #[uniffi(default = false)]
    pub byte_order_mark: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct ExportCounts {
    pub records: u64,
    /// Text cells that start with `=`, `+`, `-`, `@`, a tab or a carriage return.
    pub formula_cells: u64,
    /// Cells the formula guard changed.
    pub guarded: u64,
}

/// A file written a record at a time, so a large export is never held whole. Call `start` once, then one record call for each row or item, then `finish`, and join the bytes each returns.
#[derive(uniffi::Object)]
pub struct TransferExporter {
    exporter: Mutex<transfer::Exporter>,
}

fn configured(
    exporter: transfer::Exporter,
    options: ExportOptions,
) -> Result<Arc<TransferExporter>, MarfaError> {
    let mut exporter = exporter;
    if options.guard_formulas {
        exporter = exporter.with_formula_guard()?;
    }
    if options.byte_order_mark {
        exporter = exporter.with_byte_order_mark()?;
    }
    Ok(Arc::new(TransferExporter {
        exporter: Mutex::new(exporter),
    }))
}

impl TransferExporter {
    fn exporter(&self) -> Result<MutexGuard<'_, transfer::Exporter>, MarfaError> {
        self.exporter.lock().map_err(|_| MarfaError::faulted())
    }
}

guarded! {
    #[uniffi::export]
    impl TransferExporter {
        /// For the rows of a table with these `columns`, each written with its id first.
        #[uniffi::constructor(default(options = None))]
        pub fn for_rows(
            format: TransferFormat,
            columns: JsonObject,
            options: Option<ExportOptions>,
        ) -> Result<Arc<Self>, MarfaError> {
            configured(
                transfer::Exporter::rows(format.into(), &columns.into_map()?)?,
                options.unwrap_or_default(),
            )
        }

        /// For items of one type with these `fields`, each written with its id first, then its tags and its own time, `occurred_at`, last.
        #[uniffi::constructor(default(options = None))]
        pub fn for_items(
            format: TransferFormat,
            fields: JsonObject,
            options: Option<ExportOptions>,
        ) -> Result<Arc<Self>, MarfaError> {
            configured(
                transfer::Exporter::items(format.into(), &fields.into_map()?)?,
                options.unwrap_or_default(),
            )
        }

        /// The header row of a delimited file, or the opening of a JSON list.
        pub fn start(&self) -> Result<Vec<u8>, MarfaError> {
            Ok(self.exporter()?.start()?)
        }

        pub fn row(&self, id: String, values: JsonObject) -> Result<Vec<u8>, MarfaError> {
            Ok(self.exporter()?.row(&id, &values.into_map()?)?)
        }

        /// An item as Marfa answers it: `occurred_at` is its own time, an RFC 3339 instant in UTC.
        pub fn item(
            &self,
            id: String,
            properties: JsonObject,
            tags: Vec<String>,
            occurred_at: String,
        ) -> Result<Vec<u8>, MarfaError> {
            Ok(self
                .exporter()?
                .item(&id, &properties.into_map()?, &tags, &occurred_at)?)
        }

        /// What ends the file.
        pub fn finish(&self) -> Result<Vec<u8>, MarfaError> {
            Ok(self.exporter()?.finish())
        }

        pub fn counts(&self) -> Result<ExportCounts, MarfaError> {
            let written = self.exporter()?.written();
            Ok(ExportCounts {
                records: written.records,
                formula_cells: written.formula_cells,
                guarded: written.guarded,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Map, json};

    use super::*;

    const TABLE: &str = "01900000-0000-7000-8000-00000000c0de";

    fn columns() -> JsonObject {
        let Value::Object(columns) = json!({
            "name": { "type": "string", "label": "Name", "required": true },
            "vintage": { "type": "integer", "label": "Vintage" },
            "note": { "type": "string", "label": "Note" },
        }) else {
            unreachable!()
        };
        columns.into()
    }

    fn cellar() -> ImportTarget {
        ImportTarget::Rows {
            item_id: TABLE.into(),
            table: "wines".into(),
            columns: columns(),
        }
    }

    fn keyed(column: &str) -> ImportOptions {
        ImportOptions {
            match_key: Some(column.into()),
            ..ImportOptions::default()
        }
    }

    fn file(text: &str) -> Arc<TransferFile> {
        TransferFile::read(text.as_bytes().to_vec(), TransferFormat::Csv, None).unwrap()
    }

    fn reply(status: u16, body: Value) -> TransferAnswer {
        TransferAnswer::Reply {
            status,
            body: body.to_string(),
            retry_after_seconds: None,
        }
    }

    /// The parts of Marfa's API an import calls, holding one table's rows. It answers in the JSON text an app would receive.
    #[derive(Default)]
    struct Marfa {
        rows: Vec<(String, Map<String, Value>)>,
        sent: Vec<TransferRequest>,
        lose_the_next_write: bool,
        items_made: usize,
        kept: Map<String, Value>,
    }

    impl Marfa {
        fn answer(&mut self, request: &TransferRequest) -> TransferAnswer {
            self.sent.push(request.clone());
            let body: Value = request
                .body
                .as_deref()
                .map_or(Value::Null, |text| serde_json::from_str(text).unwrap());
            match (request.method, request.path.as_str()) {
                (TransferMethod::Get, path) if path.ends_with("/rows") => {
                    let data: Vec<Value> = self
                        .rows
                        .iter()
                        .map(|(id, values)| json!({ "id": id, "values": values }))
                        .collect();
                    reply(200, json!({ "data": data, "next_cursor": null }))
                }
                (TransferMethod::Get, "/items") => {
                    reply(200, json!({ "data": [], "next_cursor": null }))
                }
                (TransferMethod::Post, "/items") => {
                    self.items_made += 1;
                    reply(201, json!({ "item": { "id": body["id"] } }))
                }
                (TransferMethod::Post, path) if path.ends_with("/rows") => {
                    let key = request.idempotency_key.clone().unwrap();
                    if let Some(kept) = self.kept.get(&key) {
                        return reply(200, kept.clone());
                    }
                    let mut results = Vec::new();
                    for op in body["operations"].as_array().unwrap() {
                        let id = op["id"].as_str().unwrap();
                        let values = op["values"].as_object().cloned().unwrap_or_default();
                        let at = self.rows.iter().position(|(held, _)| held == id);
                        let outcome = match (op["op"].as_str().unwrap(), at) {
                            ("put", None) => {
                                self.rows.push((id.into(), values));
                                "created"
                            }
                            ("put", Some(at)) if self.rows[at].1 == values => "unchanged",
                            ("put", Some(at)) => {
                                self.rows[at].1 = values;
                                "replaced"
                            }
                            ("patch", Some(at)) => {
                                for (column, wanted) in op["expect"].as_object().unwrap() {
                                    if self.rows[at].1.get(column).unwrap_or(&Value::Null) != wanted
                                    {
                                        return reply(
                                            409,
                                            json!({ "error": { "code": "row_changed", "message": "changed", "details": { "operation": 0 } } }),
                                        );
                                    }
                                }
                                self.rows[at].1.extend(values);
                                "patched"
                            }
                            other => panic!("not an operation of the API: {other:?}"),
                        };
                        results.push(json!({ "id": id, "outcome": outcome }));
                    }
                    let answer = json!({ "batch": "b1", "results": results });
                    self.kept.insert(key, answer.clone());
                    if std::mem::take(&mut self.lose_the_next_write) {
                        return TransferAnswer::Lost;
                    }
                    reply(200, answer)
                }
                other => panic!("a request the API does not have: {other:?}"),
            }
        }
    }

    fn drive(machine: &ImportMachine, mut step: TransferStep, marfa: &mut Marfa) -> TransferReport {
        loop {
            match step {
                TransferStep::Done { report } => return report,
                TransferStep::Send { request } => {
                    let answer = marfa.answer(&request);
                    step = machine.feed(answer).unwrap();
                }
            }
        }
    }

    fn writes(marfa: &Marfa) -> usize {
        marfa
            .sent
            .iter()
            .filter(|request| request.method == TransferMethod::Post)
            .count()
    }

    #[test]
    fn a_file_is_read_previewed_confirmed_and_saved_and_the_report_says_how_to_undo_it() {
        let file = file("Name,Vintage,Note\n\"Rioja, Reserva\",2019,\"two\nlines\"\nFino,2020,\n");
        assert_eq!(
            file.summary(),
            SheetSummary {
                sheet: None,
                headers: vec!["Name".into(), "Vintage".into(), "Note".into()],
                records: 2
            }
        );
        let machine = file.begin_import(cellar(), keyed("name"), false).unwrap();
        assert_eq!(
            machine.routing()[1],
            ColumnRoute {
                header: "Vintage".into(),
                to: Some("vintage".into())
            }
        );
        assert!(machine.preview().unwrap().is_none());

        let mut marfa = Marfa::default();
        let first = machine.start().unwrap();
        let previewed = drive(&machine, first, &mut marfa);
        assert_eq!(previewed.not_attempted, 2, "a preview writes nothing");
        assert_eq!(writes(&marfa), 0);
        let preview = machine.preview().unwrap().unwrap();
        assert_eq!(
            preview.counts,
            PreviewCounts {
                new: 2,
                changed: 0,
                unchanged: 0,
                refused: 0
            }
        );
        assert_eq!(preview.records[0].place, RecordPlace::Line { number: 2 });
        assert_eq!(preview.records[0].key.as_deref(), Some("Rioja, Reserva"));

        let step = machine.confirm().unwrap();
        let TransferStep::Send { request } = &step else {
            panic!("{step:?}");
        };
        assert_eq!(request.method, TransferMethod::Post);
        assert!(request.path.ends_with("/rows"), "{}", request.path);
        let body: Value = serde_json::from_str(request.body.as_ref().unwrap()).unwrap();
        assert_eq!(body["operations"].as_array().unwrap().len(), 2);
        let report = drive(&machine, step, &mut marfa);
        assert!(report.complete, "{report:?}");
        assert_eq!(report.created, 2);
        assert_eq!(report.undo.row_batches, vec!["b1".to_string()]);
        assert_eq!(marfa.rows.len(), 2);
        assert_eq!(marfa.rows[0].1["note"], json!("two\nlines"));
    }

    #[test]
    fn an_unchanged_export_imported_again_into_the_same_table_changes_nothing() {
        let mut marfa = Marfa::default();
        let machine = file("Name,Vintage,Note\nRioja,2019,=1+1\nFino,2020,\n")
            .begin_import(cellar(), keyed("name"), true)
            .unwrap();
        let first = machine.start().unwrap();
        assert_eq!(drive(&machine, first, &mut marfa).created, 2);
        let written = marfa.sent.len();

        for format in [
            TransferFormat::Csv,
            TransferFormat::Tsv,
            TransferFormat::Json,
            TransferFormat::JsonLines,
        ] {
            let exporter = TransferExporter::for_rows(format, columns(), None).unwrap();
            let mut bytes = exporter.start().unwrap();
            for (id, values) in &marfa.rows {
                bytes.extend(exporter.row(id.clone(), values.clone().into()).unwrap());
            }
            bytes.extend(exporter.finish().unwrap());
            assert_eq!(exporter.counts().unwrap().records, 2);
            assert_eq!(exporter.counts().unwrap().formula_cells, 1, "{format:?}");

            let again = TransferFile::read(bytes, format, None).unwrap();
            let machine = again
                .begin_import(
                    cellar(),
                    ImportOptions {
                        match_id: Some("id".into()),
                        ..ImportOptions::default()
                    },
                    true,
                )
                .unwrap();
            let first = machine.start().unwrap();
            let report = drive(&machine, first, &mut marfa);
            assert_eq!(
                (report.unchanged, report.created, report.updated),
                (2, 0, 0),
                "{format:?}: {report:?}"
            );
            assert!(report.complete);
        }
        assert_eq!(
            marfa
                .sent
                .iter()
                .skip(written)
                .filter(|request| request.method == TransferMethod::Post)
                .count(),
            0,
            "no write was sent"
        );
    }

    #[test]
    fn a_row_edited_after_the_preview_is_left_as_it_is_and_reported() {
        let mut marfa = Marfa::default();
        marfa.rows.push((
            "01900000-0000-7000-8000-000000000001".into(),
            json!({ "name": "Rioja", "vintage": 2019 })
                .as_object()
                .unwrap()
                .clone(),
        ));
        let machine = file("Name,Vintage\nRioja,2020\n")
            .begin_import(cellar(), keyed("name"), false)
            .unwrap();
        let first = machine.start().unwrap();
        drive(&machine, first, &mut marfa);
        let preview = machine.preview().unwrap().unwrap();
        assert_eq!(preview.counts.changed, 1);
        let PreviewOutcome::Changed { changes } = &preview.records[0].outcome else {
            panic!("{preview:?}");
        };
        assert_eq!(
            changes[0],
            FieldChange {
                field: "vintage".into(),
                current: JsonValue::Integer(2019),
                file: JsonValue::Integer(2020)
            }
        );

        marfa.rows[0].1.insert("vintage".into(), json!(2018));
        let step = machine.confirm().unwrap();
        let report = drive(&machine, step, &mut marfa);
        assert_eq!(report.changed_since_preview.len(), 1, "{report:?}");
        assert_eq!(report.updated, 0);
        assert_eq!(marfa.rows[0].1["vintage"], json!(2018), "the edit stands");
    }

    #[test]
    fn a_lost_answer_is_settled_by_sending_again_under_its_key_and_nothing_is_written_twice() {
        let mut marfa = Marfa {
            lose_the_next_write: true,
            ..Marfa::default()
        };
        let machine = file("Name,Vintage\nRioja,2019\nFino,2020\n")
            .begin_import(cellar(), keyed("name"), true)
            .unwrap();
        let first = machine.start().unwrap();
        let report = drive(&machine, first, &mut marfa);
        assert_eq!(writes(&marfa), 2, "the write was sent again under its key");
        assert_eq!(marfa.rows.len(), 2);
        assert_eq!(report.created, 2, "{report:?}");
        assert!(report.unsettled.is_empty());
    }

    #[test]
    fn a_stopped_import_reports_every_record_once() {
        let machine = file("Name,Vintage\nRioja,2019\nFino,2020\n")
            .begin_import(cellar(), keyed("name"), true)
            .unwrap();
        let TransferStep::Send { .. } = machine.start().unwrap() else {
            panic!("the first step sends a read");
        };
        let report = machine.interrupt_unsent("Cancelled.".into()).unwrap();
        assert_eq!(report.not_attempted, 2);
        assert_eq!(report.stopped.as_deref(), Some("Cancelled."));
        assert!(!report.complete);
        assert_eq!(machine.report().unwrap(), report);
    }

    /// Answers requests until the machine asks for one that writes, and returns it unanswered.
    fn until_a_write(machine: &ImportMachine, marfa: &mut Marfa) -> TransferRequest {
        let mut step = machine.start().unwrap();
        loop {
            let TransferStep::Send { request } = step else {
                panic!("the import ended before a write: {step:?}");
            };
            if request.method == TransferMethod::Post {
                return request;
            }
            let answer = marfa.answer(&request);
            step = machine.feed(answer).unwrap();
        }
    }

    #[test]
    fn a_second_start_gives_the_same_step_and_sends_no_second_write() {
        let machine = file("Name,Vintage\nRioja,2019\n")
            .begin_import(
                ImportTarget::NewTable {
                    title: "Cellar".into(),
                },
                ImportOptions::default(),
                true,
            )
            .unwrap();
        let first = machine.start().unwrap();
        assert_eq!(machine.start().unwrap(), first);
        let TransferStep::Send { request } = &first else {
            panic!("{first:?}");
        };
        assert_eq!(request.path, "/items");
    }

    #[test]
    fn a_stop_while_a_write_is_in_flight_leaves_it_unsettled_and_a_stop_before_it_left_does_not() {
        let stopped = |in_flight: bool| {
            let mut marfa = Marfa::default();
            let machine = file("Name,Vintage\nRioja,2019\nFino,2020\n")
                .begin_import(cellar(), keyed("name"), true)
                .unwrap();
            until_a_write(&machine, &mut marfa);
            let report = if in_flight {
                machine.interrupt("Cancelled.".into())
            } else {
                machine.interrupt_unsent("Cancelled.".into())
            }
            .unwrap();
            assert_eq!(machine.report().unwrap(), report, "true after the stop");
            assert_eq!(report.stopped.as_deref(), Some("Cancelled."));
            report
        };
        let sent = stopped(true);
        assert_eq!(
            (sent.unsettled.len(), sent.not_attempted),
            (2, 0),
            "{sent:?}"
        );
        let unsent = stopped(false);
        assert_eq!(
            (unsent.unsettled.len(), unsent.not_attempted),
            (0, 2),
            "{unsent:?}"
        );
    }

    #[test]
    fn a_stop_while_a_table_is_being_made_names_the_table_that_may_exist() {
        let machine = file("Name\nRioja\n")
            .begin_import(
                ImportTarget::NewTable {
                    title: "Cellar".into(),
                },
                ImportOptions::default(),
                true,
            )
            .unwrap();
        let TransferStep::Send { request } = machine.start().unwrap() else {
            panic!("the first step makes the table");
        };
        let body: Value = serde_json::from_str(request.body.as_ref().unwrap()).unwrap();
        let report = machine.interrupt("Cancelled.".into()).unwrap();
        assert_eq!(report.table, None);
        assert_eq!(report.table_maybe, body["id"].as_str().map(String::from));
        assert!(!report.complete);
    }

    #[test]
    fn a_wait_marfa_asks_for_is_passed_on_up_to_five_minutes_and_longer_stops_the_import() {
        let waits = |seconds: u64| {
            let machine = file("Name\nRioja\n")
                .begin_import(cellar(), keyed("name"), true)
                .unwrap();
            machine.start().unwrap();
            machine
                .feed(TransferAnswer::Reply {
                    status: 429,
                    body: json!({ "error": { "code": "rate_limited", "message": "slow down" } })
                        .to_string(),
                    retry_after_seconds: Some(seconds),
                })
                .unwrap()
        };
        let TransferStep::Send { request } = waits(300) else {
            panic!("a wait of five minutes is kept");
        };
        assert_eq!(request.delay_seconds, 300);
        let TransferStep::Done { report } = waits(301) else {
            panic!("a longer wait stops the import");
        };
        assert!(report.stopped.unwrap().contains("5 minutes"));
        assert_eq!(report.not_attempted, 1);
    }

    #[test]
    fn a_preview_carries_sample_new_records_and_a_new_table_hints_at_its_dates() {
        let machine = file("Name,Opened\nRioja,03/04/2026\nFino,04/05/2026\n")
            .begin_import(
                ImportTarget::NewTable {
                    title: "Cellar".into(),
                },
                ImportOptions::default(),
                false,
            )
            .unwrap();
        let hints = machine.column_hints();
        assert_eq!(hints.len(), 1, "{hints:?}");
        assert_eq!(
            (hints[0].header.as_str(), hints[0].column.as_str()),
            ("Opened", "opened")
        );
        assert!(hints[0].layouts.contains(&"DD/MM/YYYY".to_string()));
        let mut marfa = Marfa::default();
        let first = machine.start().unwrap();
        drive(&machine, first, &mut marfa);
        let preview = machine.preview().unwrap().unwrap();
        assert_eq!(preview.counts.new, 2);
        assert_eq!(preview.samples.len(), 2);
        assert_eq!(preview.samples[0].place, RecordPlace::Line { number: 2 });
        assert_eq!(
            preview.samples[0].values.clone().into_map().unwrap()["name"],
            json!("Rioja")
        );
    }

    #[test]
    fn a_poisoned_machine_answers_fault_and_never_a_report_that_could_be_untrue() {
        let machine = file("Name,Vintage\nRioja,2019\n")
            .begin_import(cellar(), keyed("name"), true)
            .unwrap();
        let held = machine.clone();
        std::thread::spawn(move || {
            let _held = held.machine.lock().unwrap();
            panic!("a panic while the machine is locked");
        })
        .join()
        .unwrap_err();
        let fault = |result: Result<(), MarfaError>| {
            assert!(
                matches!(result, Err(MarfaError::Fault { .. })),
                "{result:?}"
            );
        };
        fault(machine.start().map(|_| ()));
        fault(machine.feed(TransferAnswer::Lost).map(|_| ()));
        fault(machine.confirm().map(|_| ()));
        fault(machine.interrupt("Cancelled.".into()).map(|_| ()));
        fault(machine.interrupt_unsent("Cancelled.".into()).map(|_| ()));
        fault(machine.report().map(|_| ()));
        fault(machine.preview().map(|_| ()));
    }

    #[test]
    fn a_poisoned_exporter_answers_fault() {
        let exporter = TransferExporter::for_rows(TransferFormat::Csv, columns(), None).unwrap();
        let held = exporter.clone();
        std::thread::spawn(move || {
            let _held = held.exporter.lock().unwrap();
            panic!("a panic while the exporter is locked");
        })
        .join()
        .unwrap_err();
        assert!(matches!(exporter.start(), Err(MarfaError::Fault { .. })));
        assert!(matches!(exporter.counts(), Err(MarfaError::Fault { .. })));
    }

    #[test]
    fn a_new_table_proposes_its_columns_and_is_made_before_it_is_filled() {
        let machine = file("Wine Name,Vintage,Price\nRioja,2019,12.5\nFino,2020,8\n")
            .begin_import(
                ImportTarget::NewTable {
                    title: "Cellar".into(),
                },
                ImportOptions::default(),
                true,
            )
            .unwrap();
        let columns = machine.new_columns().unwrap().into_map().unwrap();
        assert_eq!(columns["vintage"]["type"], json!("integer"));
        assert_eq!(columns["price"]["type"], json!("number"));
        let mut marfa = Marfa::default();
        let first = machine.start().unwrap();
        let TransferStep::Send { request } = &first else {
            panic!("{first:?}");
        };
        assert_eq!(request.path, "/items");
        let report = drive(&machine, first, &mut marfa);
        assert_eq!((report.created, marfa.items_made), (2, 1), "{report:?}");
        assert!(report.table.is_some());
    }

    #[test]
    fn items_are_matched_under_a_source_bound_to_their_type() {
        let Value::Object(fields) =
            json!({ "title": { "type": "string" }, "sku": { "type": "string" } })
        else {
            unreachable!()
        };
        let machine = file("sku,title\nA1,Rioja\n")
            .begin_import(
                ImportTarget::Items {
                    type_id: "core.wine".into(),
                    fields: fields.into(),
                },
                ImportOptions {
                    name: "cellar".into(),
                    match_key: Some("sku".into()),
                    ..ImportOptions::default()
                },
                false,
            )
            .unwrap();
        let TransferStep::Send { request } = machine.start().unwrap() else {
            panic!("the first step sends a read");
        };
        assert_eq!(request.path, "/items");
        assert!(request.query.contains(&QueryParameter {
            name: "source".into(),
            value: "import:core.wine/cellar".into()
        }));

        let refused = file("sku,title\nA1,Rioja\n")
            .begin_import(
                ImportTarget::Items {
                    type_id: "core.wine".into(),
                    fields: JsonObject::default(),
                },
                ImportOptions::default(),
                false,
            )
            .map(|_| ())
            .unwrap_err();
        assert!(matches!(refused, MarfaError::Invalid { .. }), "{refused:?}");
    }

    #[test]
    fn items_are_exported_with_their_tags_and_own_time_and_an_own_time_column_is_accepted_on_import()
     {
        let Value::Object(fields) = json!({ "title": { "type": "string" } }) else {
            unreachable!()
        };
        let properties: JsonObject = json!({ "title": "Rioja" })
            .as_object()
            .unwrap()
            .clone()
            .into();
        let written = |format: TransferFormat| {
            let exporter =
                TransferExporter::for_items(format, fields.clone().into(), None).unwrap();
            let mut bytes = exporter.start().unwrap();
            bytes.extend(
                exporter
                    .item(
                        "01900000-0000-7000-8000-000000000001".into(),
                        properties.clone(),
                        vec!["red".into()],
                        "2026-10-03T09:30:00.000Z".into(),
                    )
                    .unwrap(),
            );
            bytes.extend(exporter.finish().unwrap());
            String::from_utf8(bytes).unwrap()
        };
        assert_eq!(
            written(TransferFormat::Csv),
            "id,title,tags,occurred_at\r\n01900000-0000-7000-8000-000000000001,Rioja,\"[\"\"red\"\"]\",2026-10-03T09:30:00.000Z\r\n"
        );
        assert!(
            written(TransferFormat::JsonLines)
                .contains("\"tags\":[\"red\"],\"occurred_at\":\"2026-10-03T09:30:00.000Z\"")
        );

        let items = ImportTarget::Items {
            type_id: "core.wine".into(),
            fields: fields.into(),
        };
        let options = ImportOptions {
            name: "cellar".into(),
            match_key: Some("title".into()),
            ..ImportOptions::default()
        };
        assert!(
            file("title,occurred_at\nRioja,2026-10-03T09:30:00Z\n")
                .begin_import(items, options, false)
                .is_ok()
        );
    }

    #[test]
    fn a_hostile_or_untidy_file_is_an_error_the_app_can_show_and_never_an_abort() {
        for (bytes, format) in [
            (b"PK\x03\x04 not a workbook".to_vec(), TransferFormat::Xlsx),
            (vec![0xFF, 0xFE, 0x00], TransferFormat::Csv),
            (b"a,a\n1,2\n".to_vec(), TransferFormat::Csv),
            (b"{\"not\":\"a list\"}".to_vec(), TransferFormat::Json),
            (Vec::new(), TransferFormat::Csv),
        ] {
            let error = TransferFile::read(bytes, format, None)
                .map(|_| ())
                .unwrap_err();
            let MarfaError::Invalid { message } = error else {
                panic!("{error:?}");
            };
            assert!(!message.is_empty());
        }
        assert!(matches!(
            workbook_sheet_names(b"garbage".to_vec()),
            Err(MarfaError::Invalid { .. })
        ));
        let latin = TransferFile::read(
            b"name\ncaf\xe9\n".to_vec(),
            TransferFormat::Csv,
            Some(FileReadOptions {
                encoding: Some("windows-1252".into()),
                sheet: None,
            }),
        )
        .unwrap();
        assert_eq!(latin.summary().records, 1);
        assert!(
            TransferFile::read(b"name\ncaf\xe9\n".to_vec(), TransferFormat::Csv, None).is_err(),
            "the witness: the same bytes are refused without the encoding"
        );
    }

    #[test]
    fn an_unclear_date_is_refused_until_a_layout_is_given() {
        let Value::Object(columns) =
            json!({ "name": { "type": "string" }, "opened": { "type": "date" } })
        else {
            unreachable!()
        };
        let target = |columns: &Map<String, Value>| ImportTarget::Rows {
            item_id: TABLE.into(),
            table: "wines".into(),
            columns: columns.clone().into(),
        };
        let counts = |options: ImportOptions| {
            let machine = file("name,opened\nRioja,03/04/2026\n")
                .begin_import(target(&columns), options, false)
                .unwrap();
            let mut marfa = Marfa::default();
            let first = machine.start().unwrap();
            drive(&machine, first, &mut marfa);
            machine.preview().unwrap().unwrap().counts
        };
        assert_eq!(counts(keyed("name")).refused, 1);
        let counts = counts(ImportOptions {
            date_format: Some("DD/MM/YYYY".into()),
            ..keyed("name")
        });
        assert_eq!((counts.refused, counts.new), (0, 1));
    }

    #[test]
    fn the_formula_guard_changes_only_what_it_counts_and_a_workbook_cannot_be_written() {
        let write = |options: Option<ExportOptions>| {
            let exporter =
                TransferExporter::for_rows(TransferFormat::Csv, columns(), options).unwrap();
            let mut bytes = exporter.start().unwrap();
            let values = json!({ "name": "=SUM(A1)", "note": "fine" });
            bytes.extend(
                exporter
                    .row("r1".into(), values.as_object().unwrap().clone().into())
                    .unwrap(),
            );
            (
                String::from_utf8(bytes).unwrap(),
                exporter.counts().unwrap(),
            )
        };
        let (plain, counts) = write(None);
        assert!(plain.contains("\r\nr1,=SUM(A1),,fine"), "{plain:?}");
        assert_eq!((counts.formula_cells, counts.guarded), (1, 0));
        let (guarded, counts) = write(Some(ExportOptions {
            guard_formulas: true,
            byte_order_mark: true,
        }));
        assert!(guarded.starts_with('\u{feff}'));
        assert!(guarded.contains("r1,'=SUM(A1),,fine"), "{guarded:?}");
        assert_eq!((counts.formula_cells, counts.guarded), (1, 1));

        let refused = TransferExporter::for_rows(TransferFormat::Xlsx, columns(), None)
            .map(|_| ())
            .unwrap_err();
        assert!(matches!(refused, MarfaError::Invalid { .. }));
        for format in [TransferFormat::Json, TransferFormat::JsonLines] {
            for options in [
                ExportOptions {
                    guard_formulas: true,
                    byte_order_mark: false,
                },
                ExportOptions {
                    guard_formulas: false,
                    byte_order_mark: true,
                },
            ] {
                let refused = TransferExporter::for_rows(format, columns(), Some(options))
                    .map(|_| ())
                    .unwrap_err();
                assert!(
                    matches!(refused, MarfaError::Invalid { .. }),
                    "{format:?} {options:?}"
                );
            }
        }
    }

    #[test]
    fn a_file_name_names_its_format() {
        assert_eq!(
            transfer_format_for_extension("NDJSON".into()),
            Some(TransferFormat::JsonLines)
        );
        assert_eq!(transfer_format_for_extension("pdf".into()), None);
    }
}
