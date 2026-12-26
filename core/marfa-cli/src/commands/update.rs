use clap::Subcommand;
use serde_json::Value;

use super::housekeeping;
use crate::error::CliError;
use crate::output::{Printer, printable};
use crate::remote::Remote;
use crate::remote::request::Request;

#[derive(Debug, Subcommand)]
pub enum UpdateCommand {
    /// The release the server runs, the newest release it found and when, when
    /// it next checks, and whether and how it can be updated. It asks GitHub
    /// nothing: `marfa update check` checks now. Requires `instance.read`.
    Status,
    /// Have the server ask GitHub for the newest release now, then print what
    /// `marfa update status` prints. When the check fails, or one is already
    /// running, the command exits 3 and gives the reason. Requires
    /// `instance.maintain` to check and `instance.read` to print what the check
    /// found: with `instance.maintain` alone, the check runs and the server then
    /// refuses to say what it found.
    Check,
    /// Have the server update itself to the newest release it found, where it
    /// runs as the service `marfa server install` set up. Elsewhere it changes
    /// nothing and says the step to take on the host. It also changes nothing
    /// while the server keeps the record of an earlier update, and names that
    /// release and the step. Requires `instance.maintain`.
    ///
    /// Before anything it downloaded runs, the server checks GitHub's proof that
    /// Marfa's release workflow made the release. When the proof is missing or
    /// does not hold, the update ends with nothing changed, and
    /// `marfa update status` gives the reason in `last`.
    ///
    /// A release opens the database of any earlier release from 0.0.86 on,
    /// except one that 0.0.88 wrote, and upgrades it in place. When the
    /// database holds rows, the release first keeps a copy beside it as
    /// `marfa.db.before-upgrade`. The server asks the newer release first, and
    /// when it cannot open the database, the update ends with nothing changed:
    /// the server stays on its release, and `marfa update status` gives the
    /// reason in `last`. The way to move is then to export, make a new install
    /// of the newer release and restore the archive there.
    Start,
}

pub fn status_request() -> Request {
    Request::get(&["update"])
}

pub fn check_request() -> Request {
    housekeeping::run_request("release-check")
}

pub fn start_request() -> Request {
    Request::post(&["update"])
}

pub fn run(command: UpdateCommand, remote: &Remote, out: &Printer) -> Result<(), CliError> {
    match command {
        UpdateCommand::Status => out.value(&remote.json(&status_request())?),
        UpdateCommand::Check => check(remote, out),
        UpdateCommand::Start => {
            let answer = remote.json(&start_request())?;
            out.report(&answer, |answer| {
                let to = answer
                    .pointer("/progress/release")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                format!("updating to {}", printable(to))
            })
        }
    }
}

fn check(remote: &Remote, out: &Printer) -> Result<(), CliError> {
    let run = remote.json(&check_request()).map_err(|error| {
        let CliError::Refused { code, .. } = &error else {
            return error;
        };
        match code.as_str() {
            "housekeeping_job_not_found" => CliError::ReleaseCheckOff {
                error: Box::new(error),
            },
            "housekeeping_job_running" => CliError::ReleaseCheckRunning {
                error: Box::new(error),
            },
            _ => error,
        }
    })?;
    let failed = |reason: &Value| {
        let reason = reason.as_str().unwrap_or("the server did not say why");
        CliError::ReleaseCheckFailed(printable(reason))
    };
    // A failed run left the stored answer as an earlier check wrote it.
    if run["outcome"] != "succeeded" {
        return Err(failed(&run["error"]));
    }
    let update = remote.json(&status_request())?;
    out.value(&update)?;
    match update.pointer("/check_error/message") {
        Some(reason) => Err(failed(reason)),
        None => Ok(()),
    }
}
