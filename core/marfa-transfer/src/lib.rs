#![forbid(unsafe_code)]

mod cap;
mod convert;
mod error;
mod export;
mod import;
pub mod json;
mod link;
mod number_format;
pub mod read;
mod resolve;
mod room;
mod run;
mod sheet;
#[cfg(test)]
mod stand_in;
mod target;

pub use convert::Formats;
pub use error::Refusal;
pub use export::{Exporter, Written};
pub use import::Import;
pub use link::Link;
pub use resolve::{
    LinkSpec, Registry, item_type, link_specs, resolve_links, table_columns, type_fields,
};
pub use room::MAX_KEPT_BYTES;
pub use run::{Among, Answer, Machine, Method, Progress, Report, Request, Step, outline};
pub use target::{Options, Target};

#[cfg(test)]
mod tests;
