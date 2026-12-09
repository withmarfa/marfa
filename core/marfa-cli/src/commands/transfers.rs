use std::path::PathBuf;

use clap::Subcommand;
use serde_json::{Value, json};

use super::BodySource;
use super::transfer::{self, download::Sink};
use crate::error::CliError;
use crate::output::{self, Printer};
use crate::remote::Remote;
use crate::remote::request::Request;

#[derive(Debug, Subcommand)]
pub enum TransfersCommand {
    /// Start an import or an export on the server from the request body, an `import` or an `export` object. An import names the file, its target and its options, and without `confirm: true` stops at `previewed` and saves nothing. An export names what to write and its format, and its file is fetched with `marfa transfers file`.
    Start(BodySource),
    /// A transfer's phase, progress, preview and report. Only the key that started it, or any access token of the refresh chain of the app that started it, reads it.
    Show {
        /// The transfer id.
        id: String,
    },
    /// The open transfers this key or app started, each as its phase and times, without its preview or report. A key that maintains the instance sees every open transfer.
    List,
    /// Write a previewed import. Refused on any other phase.
    Confirm {
        /// The transfer id.
        id: String,
    },
    /// Stop a transfer: nothing more is sent, what was saved stands and the report says what was not attempted. The key that started it, any access token of the refresh chain of the app that started it, or a key that maintains the instance may cancel it.
    Cancel {
        /// The transfer id.
        id: String,
    },
    /// Fetch a completed export's file, kept for 7 days. Only the key that started it, or any access token of the refresh chain of the app that started it, reads it.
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

pub fn list_request() -> Request {
    Request::get(&["transfers"])
}

fn list_text(answer: &Value) -> String {
    let open = answer["data"].as_array().cloned().unwrap_or_default();
    if open.is_empty() {
        return "no transfers are open".to_string();
    }
    let names = [
        "id",
        "kind",
        "phase",
        "holder",
        "yours",
        "created_at",
        "updated_at",
    ];
    let rows: Vec<Vec<String>> = open
        .iter()
        .map(|transfer| {
            names
                .map(|name| match &transfer[name] {
                    Value::String(text) => text.clone(),
                    Value::Bool(yours) => if *yours { "yes" } else { "no" }.to_string(),
                    _ => "-".to_string(),
                })
                .to_vec()
        })
        .collect();
    let head = [
        "id", "kind", "phase", "holder", "yours", "created", "updated",
    ]
    .map(String::from)
    .to_vec();
    output::table_with_head(&head, &rows).join("\n")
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
        return file(id, output.as_deref(), remote, out);
    }
    if let TransfersCommand::List = &command {
        return out.report(&remote.json(&list_request())?, list_text);
    }
    let request = match &command {
        TransfersCommand::Start(body) => start_request(body.read()?),
        TransfersCommand::Show { id } => show_request(id),
        TransfersCommand::Confirm { id } => confirm_request(id),
        TransfersCommand::Cancel { id } => cancel_request(id),
        TransfersCommand::List | TransfersCommand::File { .. } => {
            unreachable!("answered above")
        }
    };
    out.value(&remote.json(&request)?)
}

fn file(
    id: &str,
    output: Option<&std::path::Path>,
    remote: &Remote,
    out: &Printer,
) -> Result<(), CliError> {
    crate::interrupt::stop_on_interrupt();
    let mut sink = Sink::open(output)?;
    let transfer = transfer::poll::read(remote, id)?;
    let size = transfer::exportable(&transfer)?;
    let Some(content_type) = transfer::download::download(remote, id, size, &mut sink)? else {
        transfer::poll::file_not_written(id);
        crate::errln!("Stopped by Ctrl-C. Nothing was written.");
        crate::interrupt::ended_by_interrupt();
        return Ok(());
    };
    sink.publish()
        .inspect_err(|_| transfer::poll::file_not_written(id))?;
    // Bytes to stdout are the answer; a report there would corrupt it.
    if let Some(path) = output {
        out.report(
            &json!({ "id": id, "path": path, "size_bytes": size, "mime_type": content_type }),
            |_| {
                format!(
                    "{size} byte(s) of {} into {}",
                    crate::output::printable(&content_type),
                    path.display()
                )
            },
        )?;
    }
    Ok(())
}
