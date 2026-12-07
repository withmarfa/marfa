use std::path::PathBuf;

use clap::Subcommand;
use serde_json::json;

use super::BodySource;
use crate::error::CliError;
use crate::output::Printer;
use crate::remote::Remote;
use crate::remote::request::Request;

#[derive(Debug, Subcommand)]
pub enum TransfersCommand {
    /// Start a spreadsheet import on the server from the request body, an `import` object naming the file, its target and its options. Without `confirm: true` the transfer stops at `previewed` and saves nothing.
    Start(BodySource),
    /// A transfer's phase, progress, preview and report. Only the key that started it reads it.
    Show {
        /// The transfer id.
        id: String,
    },
    /// Write a previewed transfer. Refused on any other phase.
    Confirm {
        /// The transfer id.
        id: String,
    },
    /// Stop a transfer: nothing more is sent, what was saved stands and the report says what was not attempted.
    Cancel {
        /// The transfer id.
        id: String,
    },
    /// Fetch a finished export's file. Only the key that started it reads it.
    File {
        /// The transfer id.
        id: String,
        /// Where to write the file. Omitted, it goes to stdout.
        #[arg(long, value_name = "PATH")]
        output: Option<PathBuf>,
    },
}

pub fn start_request(body: serde_json::Value) -> Request {
    Request::post(&["transfers"]).json(body)
}

pub fn show_request(id: &str) -> Request {
    Request::get(&["transfers", id])
}

pub fn confirm_request(id: &str) -> Request {
    Request::post(&["transfers", id, "confirm"])
}

pub fn cancel_request(id: &str) -> Request {
    Request::post(&["transfers", id, "cancel"])
}

pub fn file_request(id: &str) -> Request {
    Request::get(&["transfers", id, "file"]).streamed()
}

pub fn run(command: TransfersCommand, remote: &Remote, out: &Printer) -> Result<(), CliError> {
    if let TransfersCommand::File { id, output } = &command {
        let (content_type, mut reader) = remote.stream(&file_request(id))?;
        let written = super::blobs::save(&mut reader, output.as_deref(), None)?;
        // Bytes to stdout are the answer; a report there would corrupt it.
        if let Some(path) = output {
            out.report(
                &json!({ "id": id, "path": path, "size_bytes": written, "mime_type": content_type }),
                |_| {
                    format!(
                        "{written} byte(s) of {} into {}",
                        crate::output::printable(&content_type),
                        path.display()
                    )
                },
            )?;
        }
        return Ok(());
    }
    let request = match &command {
        TransfersCommand::Start(body) => start_request(body.read()?),
        TransfersCommand::Show { id } => show_request(id),
        TransfersCommand::Confirm { id } => confirm_request(id),
        TransfersCommand::Cancel { id } => cancel_request(id),
        TransfersCommand::File { .. } => unreachable!("the file is streamed above"),
    };
    out.value(&remote.json(&request)?)
}
