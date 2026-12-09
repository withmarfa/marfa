//! Import and export of table rows and items, with no I/O of its own.

#![forbid(unsafe_code)]

mod convert;
mod error;
mod export;
mod import;
pub mod json;
mod link;
pub mod read;
mod resolve;
mod run;
mod sheet;
#[cfg(any(test, feature = "testing"))]
pub mod stand_in;
mod target;

pub use convert::Formats;
pub use error::Refusal;
pub use export::{Exporter, Written};
pub use import::{
    Change, Counts, Import, Outcome, Preview, Previewed, Reason, Reasons, SAMPLES, Sample,
};
pub use link::{LINK_MARK, Link, LinkAction, LinkBy, LinkChange, LinkCounts};
pub use resolve::{
    LinkSpec, Registry, item_type, link_specs, resolve_links, table_columns, type_fields,
};
pub use run::{
    Answer, IdSource, ItemVersions, MAX_ITEM_PAGE, MAX_ITEM_PAGE_BYTES, MAX_ROW_BATCH_BYTES,
    Machine, Mark, Method, MovedLink, Rejected, RemovedLink, Report, Request, Step, Undo, Uuids,
};
pub use sheet::{Cell, DateSystem, Position, Record, Serial, Sheet, is_blank};
pub use target::{ColumnHint, NEW_COLUMN_KINDS, Options, Target, default_label, fit_name};

#[cfg(test)]
mod tests;
