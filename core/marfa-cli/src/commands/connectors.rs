use std::ffi::OsString;
use std::path::PathBuf;

use clap::{Args, Subcommand, ValueEnum};
use serde_json::{Map, Value, json};

use super::ending::{asked, at_terminal, plural};
use super::{BodySource, PageArgs, insert_opt};
use crate::error::CliError;
use crate::output::Printer;
use crate::remote::Remote;
use crate::remote::request::Request;

#[derive(Debug, Subcommand)]
pub enum ConnectorsCommand {
    /// Registered connectors, newest first: every one with `connectors.manage`
    /// or local authority, otherwise the key's own.
    List,
    /// One connector's registration.
    Get {
        /// The connector id.
        id: String,
    },
    /// Remove a registration. The connector's own key, or `connectors.manage`.
    Delete {
        /// The connector id.
        id: String,
    },
    /// Say the connector is alive. Only the key the connector is registered
    /// under can.
    Heartbeat {
        /// The connector id.
        id: String,
    },
    /// Report one run of a connector. Only the key the connector is
    /// registered under can.
    Report(ReportArgs),
    /// The runs a connector has reported, newest first.
    Runs {
        /// The connector id.
        id: String,
        #[command(flatten)]
        page: PageArgs,
    },
    /// The addresses a sender posts inbound webhooks to.
    Endpoints {
        #[command(subcommand)]
        command: EndpointsCommand,
    },
    /// What arrived at a connector's endpoints. Its own key only.
    Deliveries {
        #[command(subcommand)]
        command: DeliveriesCommand,
    },
    /// Take or renew the hold for one process, which alone may then write
    /// the state and the agreements. Its own key only.
    Hold {
        /// The connector id.
        id: String,
        /// The process's own name for itself, such as a UUID.
        #[arg(long)]
        process: String,
    },
    /// Give up the hold, if this process holds it. Its own key only.
    Release {
        /// The connector id.
        id: String,
        /// The process's own name for itself.
        #[arg(long)]
        process: String,
    },
    /// The state document a connector keeps on the instance.
    State {
        #[command(subcommand)]
        command: StateCommand,
    },
    /// What the instance keeps for a source that no connector is registered
    /// for: a removed plugin's, or an installed one's whose connector has not
    /// run since a restore. Requires `connectors.manage`.
    Kept {
        #[command(subcommand)]
        command: KeptCommand,
    },
    /// A connector's records of what it and its vendor last agreed about
    /// items. Its own key only.
    Agreements {
        #[command(subcommand)]
        command: AgreementsCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum StateCommand {
    /// The state document, `{}` until one is written. Its own key only.
    Get {
        /// The connector id.
        id: String,
    },
    /// Replace the state document with a JSON object. Its own key only.
    Put {
        /// The connector id.
        id: String,
        /// The process writing, which must hold the registration.
        #[arg(long)]
        process: String,
        /// Current problems as a JSON object of messages. Omit to preserve them; `{}` clears them.
        #[arg(long, value_name = "JSON")]
        problems: Option<String>,
        #[command(flatten)]
        body: BodySource,
    },
    /// Remove the state document, current problems, every agreement and every purged link. The connector's own
    /// key, or `connectors.manage`.
    Delete {
        /// The connector id.
        id: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum KeptCommand {
    /// Each source that no connector is registered for and that keeps a state document, agreements or purged links, with how many. A plugin is named where it is installed and its connector has not registered yet, as after a restore: that connector needs them when it next runs.
    List,
    /// Delete the state document, agreements and purged links of a source. Shows what goes and asks first, or deletes at once with `--yes`; with `--json`, or without a terminal, and without `--yes`, nothing is deleted. The source's items stay. A backup made earlier still holds them, and restoring it can bring them back. A connector that registers for the source afterwards starts from nothing, and may send or bring in everything again, with older values after a restore: where `marfa connectors kept list` names a plugin, that plugin is installed, and its connector does so when it next runs. Where it names none, the items count as your own, unless another connector claims the source: a connector that you let sync your own items can then send, change and delete them. For a source with a registered connector, use `marfa connectors state delete`.
    Clear {
        /// The source, as `marfa connectors kept list` shows it.
        source: String,
        /// Delete without asking.
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum AgreementsCommand {
    /// Set and clear agreements, from a JSON object with `set` and `clear`.
    Write {
        /// The connector id.
        id: String,
        /// The process writing, which must hold the registration.
        #[arg(long)]
        process: String,
        #[command(flatten)]
        body: BodySource,
    },
    /// The agreements of the items named, each once, in the order first named. `--json` carries each record.
    Lookup {
        /// The connector id.
        id: String,
        /// The item ids.
        #[arg(required = true)]
        items: Vec<String>,
    },
    /// The agreements, the one written longest ago first. `--json` carries each record.
    List {
        /// The connector id.
        id: String,
        /// Only the ones waiting to be carried to the vendor, or only the
        /// others.
        #[arg(long)]
        waiting: Option<bool>,
        #[command(flatten)]
        page: PageArgs,
    },
    /// The links kept from the agreements of purged items, the one purged longest ago first.
    /// Clear one with `write`, naming its item in `clear`.
    Purged {
        /// The connector id.
        id: String,
        #[command(flatten)]
        page: PageArgs,
    },
}

#[derive(Debug, Subcommand)]
pub enum EndpointsCommand {
    /// Make an endpoint. Its address is shown in full this once. The
    /// connector's own key, or `connectors.manage`.
    Create {
        /// The connector id.
        id: String,
        /// What the endpoint is for.
        #[arg(long)]
        label: Option<String>,
        /// A header whose value names a delivery, such as
        /// X-GitHub-Delivery, so a repeat is marked as one.
        #[arg(long, value_name = "HEADER")]
        duplicate_header: Option<String>,
    },
    /// A connector's endpoints, newest first, each address redacted.
    List {
        /// The connector id.
        id: String,
    },
    /// Retire an endpoint: its address stops answering.
    Retire {
        /// The connector id.
        id: String,
        /// The endpoint id.
        endpoint: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum DeliveryState {
    Pending,
    Handled,
    Any,
}

impl DeliveryState {
    pub fn as_str(self) -> &'static str {
        match self {
            DeliveryState::Pending => "pending",
            DeliveryState::Handled => "handled",
            DeliveryState::Any => "any",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum DeliveryOutcome {
    Processed,
    Duplicate,
    Rejected,
}

impl DeliveryOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            DeliveryOutcome::Processed => "processed",
            DeliveryOutcome::Duplicate => "duplicate",
            DeliveryOutcome::Rejected => "rejected",
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum DeliveriesCommand {
    /// A connector's deliveries, oldest first, the pending ones unless
    /// --state says otherwise.
    List {
        /// The connector id.
        id: String,
        /// Which deliveries: `pending` is those not yet handled, leaving out
        /// deliveries the server holds unchecked; `handled` is those handled;
        /// `any` is both, held deliveries included.
        #[arg(long, value_enum)]
        state: Option<DeliveryState>,
        /// Only what this endpoint received.
        #[arg(long, value_name = "ENDPOINT")]
        endpoint: Option<String>,
        #[command(flatten)]
        page: PageArgs,
    },
    /// A delivery's body, byte for byte.
    Body {
        /// The connector id.
        id: String,
        /// The delivery id.
        delivery: String,
        /// Where to write the bytes. Omitted, they go to stdout.
        #[arg(long, value_name = "PATH")]
        output: Option<PathBuf>,
    },
    /// Mark deliveries handled. The first mark stands.
    Handle {
        /// The connector id.
        id: String,
        /// The delivery ids.
        #[arg(required = true)]
        deliveries: Vec<String>,
        /// What the connector made of them.
        #[arg(long, value_enum)]
        outcome: DeliveryOutcome,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Outcome {
    Succeeded,
    Failed,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Succeeded => "succeeded",
            Outcome::Failed => "failed",
        }
    }
}

#[derive(Debug, Args)]
pub struct ReportArgs {
    /// The connector id.
    pub id: String,
    /// How the run ended.
    #[arg(long)]
    pub outcome: Outcome,
    /// When the run started, RFC 3339.
    #[arg(long, value_name = "TIME")]
    pub started_at: String,
    /// When the run finished, RFC 3339.
    #[arg(long, value_name = "TIME")]
    pub finished_at: String,
    /// What the run did, in a sentence.
    #[arg(long)]
    pub summary: Option<String>,
    /// What went wrong, for a run that failed.
    #[arg(long)]
    pub error: Option<String>,
}

pub fn report_request(args: &ReportArgs) -> Request {
    let mut body = Map::new();
    body.insert("outcome".into(), json!(args.outcome.as_str()));
    body.insert("started_at".into(), json!(args.started_at));
    body.insert("finished_at".into(), json!(args.finished_at));
    insert_opt(&mut body, "summary", args.summary.clone());
    insert_opt(&mut body, "error", args.error.clone());
    Request::post(&["connectors", &args.id, "runs"]).json(Value::Object(body))
}

pub fn runs_request(id: &str, page: &PageArgs) -> Request {
    Request::get(&["connectors", id, "runs"])
        .query_opt("limit", page.limit.map(|limit| limit.to_string()))
        .query_opt("cursor", page.cursor.clone())
}

pub fn endpoint_create_request(
    id: &str,
    label: Option<&str>,
    duplicate_header: Option<&str>,
) -> Request {
    let mut body = Map::new();
    insert_opt(&mut body, "label", label.map(str::to_string));
    insert_opt(
        &mut body,
        "duplicate_header",
        duplicate_header.map(str::to_string),
    );
    Request::post(&["connectors", id, "endpoints"]).json(Value::Object(body))
}

pub fn deliveries_request(
    id: &str,
    state: Option<DeliveryState>,
    endpoint: Option<&str>,
    page: &PageArgs,
) -> Request {
    Request::get(&["connectors", id, "deliveries"])
        .query_opt("state", state.map(DeliveryState::as_str))
        .query_opt("endpoint_id", endpoint)
        .query_opt("limit", page.limit.map(|limit| limit.to_string()))
        .query_opt("cursor", page.cursor.clone())
}

pub fn delivery_body_request(id: &str, delivery: &str) -> Request {
    Request::get(&["connectors", id, "deliveries", delivery, "body"]).streamed()
}

pub fn handle_request(id: &str, deliveries: &[String], outcome: DeliveryOutcome) -> Request {
    Request::post(&["connectors", id, "deliveries", "handled"])
        .json(json!({ "ids": deliveries, "outcome": outcome.as_str() }))
}

pub fn hold_request(id: &str, process: &str) -> Request {
    Request::post(&["connectors", id, "hold"]).json(json!({ "process": process }))
}

pub fn release_request(id: &str, process: &str) -> Request {
    Request::delete(&["connectors", id, "hold"]).query("process", process)
}

pub fn state_put_request(
    id: &str,
    process: &str,
    state: Value,
    problems: Option<&str>,
) -> Result<Request, CliError> {
    if !state.is_object() {
        return Err(CliError::Invalid(
            "a connector's state document is a JSON object".into(),
        ));
    }
    let mut body = json!({ "process": process, "state": state });
    if let Some(problems) = problems {
        let problems: Value = serde_json::from_str(problems)
            .map_err(|error| CliError::Invalid(format!("problems must be JSON: {error}")))?;
        if !problems
            .as_object()
            .is_some_and(|map| map.values().all(Value::is_string))
        {
            return Err(CliError::Invalid(
                "problems must be a JSON object of messages".into(),
            ));
        }
        body["problems"] = problems;
    }
    Ok(Request::put(&["connectors", id, "state"]).json(body))
}

pub fn agreements_write_request(
    id: &str,
    process: &str,
    batch: Value,
) -> Result<Request, CliError> {
    let Value::Object(mut body) = batch else {
        return Err(CliError::Invalid(
            "agreements are a JSON object with `set` and `clear`".into(),
        ));
    };
    if body.contains_key("process") {
        return Err(CliError::Invalid(
            "name the process with --process, not as `process` in --body".into(),
        ));
    }
    body.insert("process".into(), Value::String(process.to_string()));
    Ok(Request::post(&["connectors", id, "agreements"]).json(Value::Object(body)))
}

pub fn agreements_lookup_request(id: &str, items: &[String]) -> Request {
    Request::post(&["connectors", id, "agreements", "lookup"])
        .json(json!({ "item_ids": items }))
        .reading()
}

pub fn agreements_list_request(id: &str, waiting: Option<bool>, page: &PageArgs) -> Request {
    Request::get(&["connectors", id, "agreements"])
        .query_opt("waiting", waiting.map(|waiting| waiting.to_string()))
        .query_opt("limit", page.limit.map(|limit| limit.to_string()))
        .query_opt("cursor", page.cursor.clone())
}

pub fn purged_links_request(id: &str, page: &PageArgs) -> Request {
    Request::get(&["connectors", id, "agreements", "purged"])
        .query_opt("limit", page.limit.map(|limit| limit.to_string()))
        .query_opt("cursor", page.cursor.clone())
}

pub fn kept_words(kept: &Value) -> Option<String> {
    let count = |name: &str| kept[name].as_u64().unwrap_or_default();
    let mut parts = Vec::new();
    if kept["state"] == true {
        parts.push("a state document".to_string());
    }
    for (name, one, many) in [
        ("agreements", "agreement", "agreements"),
        ("purged_links", "purged link", "purged links"),
    ] {
        if count(name) > 0 {
            parts.push(plural(count(name), one, many));
        }
    }
    let last = parts.pop()?;
    Some(match parts.is_empty() {
        true => last,
        false => format!("{} and {last}", parts.join(", ")),
    })
}

fn shown_words(kept: &Value) -> String {
    let keeps = format!(
        "source {} keeps {}.",
        kept["source"].as_str().unwrap_or_default(),
        kept_words(kept).unwrap_or_else(|| "nothing".into())
    );
    match kept["plugin"].as_str() {
        Some(plugin) => format!(
            "{keeps}\nPlugin {plugin} is installed, and its connector needs this when it next runs. Without it, the connector starts from nothing: it may send or bring in everything again, with older values if this came from a restored backup."
        ),
        None => format!(
            "{keeps}\nIts items stay and count as your own, unless another connector claims this source. A connector that you let sync your own items can then send, change and delete them."
        ),
    }
}

fn cleared_words(kept: &Value) -> String {
    let mut said = format!(
        "deleted {} of source {}; its items stay",
        kept_words(kept).unwrap_or_else(|| "nothing".into()),
        kept["source"].as_str().unwrap_or_default(),
    );
    if let Some(plugin) = kept["plugin"].as_str() {
        said.push_str(&format!(
            "; plugin {plugin} is installed, and its connector starts from nothing"
        ));
    }
    said
}

fn clear_kept(source: &str, yes: bool, remote: &Remote, out: &Printer) -> Result<(), CliError> {
    if !yes {
        let can_ask = at_terminal(out);
        let listed = remote.json(&kept_request())?;
        let Some(kept) = of_source(&listed, source) else {
            let said = format!("nothing deleted: {}", not_kept(source, remote)?);
            return Err(if can_ask {
                CliError::Invalid(said)
            } else {
                CliError::Usage(said)
            });
        };
        out.report(kept, shown_words)?;
        if !can_ask {
            return Err(CliError::Usage(
                "nothing deleted: add --yes to delete this (no prompt is shown with --json or without a terminal)".into(),
            ));
        }
        if !asked("Delete this?")? {
            return Err(CliError::Invalid("nothing deleted".into()));
        }
    }
    let answer = remote.json(&kept_clear_request(source))?;
    out.report(&answer, cleared_words)
}

pub fn of_source<'a>(listed: &'a Value, source: &str) -> Option<&'a Value> {
    listed["data"]
        .as_array()?
        .iter()
        .find(|row| row["source"] == source)
}

fn not_kept(source: &str, remote: &Remote) -> Result<String, CliError> {
    let connectors = remote.json(&list_request())?;
    Ok(
        match of_source(&connectors, source).and_then(|row| row["id"].as_str()) {
            Some(id) => format!(
                "connector {id} is registered for source {source}; to delete its state, run: {}",
                state_delete_command(id, std::env::args_os())
            ),
            None => format!("`marfa connectors kept list` shows no source {source}"),
        },
    )
}

pub(crate) fn state_delete_command(id: &str, args: impl IntoIterator<Item = OsString>) -> String {
    format!(
        "marfa{} connectors state delete {id}",
        crate::hint::server_words(args)
    )
}

pub(super) fn kept_clear_command(source: &str, args: impl IntoIterator<Item = OsString>) -> String {
    format!(
        "marfa{} connectors kept clear {}",
        crate::hint::server_words(args),
        crate::hint::positional(source)
    )
}

pub fn list_request() -> Request {
    Request::get(&["connectors"])
}

fn kept_request() -> Request {
    Request::get(&["connectors", "kept"])
}

fn kept_clear_request(source: &str) -> Request {
    Request::delete(&["connectors", "kept", source])
}

fn state(command: StateCommand, remote: &Remote, out: &Printer) -> Result<(), CliError> {
    let sentence = match &command {
        StateCommand::Put { id, .. } => Some(format!("wrote the state of connector {id}")),
        StateCommand::Delete { id } => Some(format!("removed the state of connector {id}")),
        StateCommand::Get { .. } => None,
    };
    let request = match command {
        StateCommand::Get { id } => Request::get(&["connectors", &id, "state"]),
        StateCommand::Put {
            id,
            process,
            problems,
            body,
        } => state_put_request(&id, &process, body.read()?, problems.as_deref())?,
        StateCommand::Delete { id } => Request::delete(&["connectors", &id, "state"]),
    };
    let answer = remote.json(&request)?;
    match &sentence {
        Some(sentence) => out.report(&answer, |_| sentence.clone()),
        None => out.value(&answer),
    }
}

fn agreements(command: AgreementsCommand, remote: &Remote, out: &Printer) -> Result<(), CliError> {
    let all = matches!(
        &command,
        AgreementsCommand::List { page, .. } | AgreementsCommand::Purged { page, .. } if page.all
    );
    let request = match command {
        AgreementsCommand::Write { id, process, body } => {
            agreements_write_request(&id, &process, body.read()?)?
        }
        AgreementsCommand::Lookup { id, items } => agreements_lookup_request(&id, &items),
        AgreementsCommand::List { id, waiting, page } => {
            agreements_list_request(&id, waiting, &page)
        }
        AgreementsCommand::Purged { id, page } => purged_links_request(&id, &page),
    };
    out.value(&remote.pages(&request, all)?)
}

fn endpoints(command: EndpointsCommand, remote: &Remote, out: &Printer) -> Result<(), CliError> {
    match command {
        EndpointsCommand::Create {
            id,
            label,
            duplicate_header,
        } => {
            let mut made = remote.json(&endpoint_create_request(
                &id,
                label.as_deref(),
                duplicate_header.as_deref(),
            ))?;
            if let Some(path) = made.get("path").and_then(Value::as_str) {
                let url = format!("{}{path}", remote.url().trim_end_matches('/'));
                if let Some(object) = made.as_object_mut() {
                    object.insert("url".into(), Value::String(url));
                }
            }
            out.value(&made)
        }
        EndpointsCommand::List { id } => {
            out.value(&remote.json(&Request::get(&["connectors", &id, "endpoints"]))?)
        }
        EndpointsCommand::Retire { id, endpoint } => {
            let answer = remote.json(&Request::delete(&[
                "connectors",
                &id,
                "endpoints",
                &endpoint,
            ]))?;
            out.report(&answer, |_| {
                format!("retired endpoint {endpoint} of connector {id}")
            })
        }
    }
}

fn deliveries(command: DeliveriesCommand, remote: &Remote, out: &Printer) -> Result<(), CliError> {
    match command {
        DeliveriesCommand::List {
            id,
            state,
            endpoint,
            page,
        } => out.value(&remote.pages(
            &deliveries_request(&id, state, endpoint.as_deref(), &page),
            page.all,
        )?),
        DeliveriesCommand::Body {
            id,
            delivery,
            output,
        } => {
            let (_, mut reader) = remote.stream(&delivery_body_request(&id, &delivery))?;
            let written = super::blobs::save(&mut reader, output.as_deref(), None)?;
            // Bytes to stdout are the answer; a report there would corrupt it.
            if let Some(path) = output {
                out.report(
                    &json!({ "delivery": delivery, "path": path, "size_bytes": written }),
                    |_| format!("{written} byte(s) into {}", path.display()),
                )?;
            }
            Ok(())
        }
        DeliveriesCommand::Handle {
            id,
            deliveries,
            outcome,
        } => out.value(&remote.json(&handle_request(&id, &deliveries, outcome))?),
    }
}

pub fn run(command: ConnectorsCommand, remote: &Remote, out: &Printer) -> Result<(), CliError> {
    let done = match &command {
        ConnectorsCommand::Delete { id } => Some(format!("removed connector {id}")),
        _ => None,
    };
    let wrote = match &command {
        ConnectorsCommand::Heartbeat { .. } => Wrote::Heartbeat,
        ConnectorsCommand::Report(_) => Wrote::Report,
        ConnectorsCommand::Hold { id, .. } => Wrote::Hold(id.clone()),
        ConnectorsCommand::Release { id, .. } => Wrote::Release(id.clone()),
        _ => Wrote::Nothing,
    };
    let request = match command {
        ConnectorsCommand::Endpoints { command } => return endpoints(command, remote, out),
        ConnectorsCommand::Deliveries { command } => return deliveries(command, remote, out),
        ConnectorsCommand::State { command } => return state(command, remote, out),
        ConnectorsCommand::Kept {
            command: KeptCommand::Clear { source, yes },
        } => return clear_kept(&source, yes, remote, out),
        ConnectorsCommand::Kept {
            command: KeptCommand::List,
        } => kept_request(),
        ConnectorsCommand::Agreements { command } => return agreements(command, remote, out),
        ConnectorsCommand::List => list_request(),
        ConnectorsCommand::Get { id } => Request::get(&["connectors", &id]),
        ConnectorsCommand::Delete { id } => Request::delete(&["connectors", &id]),
        ConnectorsCommand::Heartbeat { id } => Request::post(&["connectors", &id, "heartbeat"]),
        ConnectorsCommand::Report(args) => report_request(&args),
        ConnectorsCommand::Runs { id, page } => runs_request(&id, &page),
        ConnectorsCommand::Hold { id, process } => hold_request(&id, &process),
        ConnectorsCommand::Release { id, process } => release_request(&id, &process),
    };
    let answer = remote.json(&request)?;
    let text = |name: &str| {
        answer
            .get(name)
            .and_then(Value::as_str)
            .map(crate::output::printable)
            .unwrap_or_default()
    };
    let sentence = match (done, &wrote) {
        (Some(sentence), _) => Some(sentence),
        (None, Wrote::Heartbeat) => Some(format!(
            "heartbeat recorded at {}",
            text("last_heartbeat_at")
        )),
        (None, Wrote::Report) => Some(format!(
            "reported a {} run as {}",
            text("outcome"),
            text("id")
        )),
        (None, Wrote::Hold(id)) => Some(format!(
            "{} {id} until {}",
            if answer.get("renewed") == Some(&Value::Bool(true)) {
                "renewed the hold on"
            } else {
                "took the hold on"
            },
            text("expires_at")
        )),
        (None, Wrote::Release(id)) => Some(format!("released the hold on {id}")),
        (None, Wrote::Nothing) => None,
    };
    match sentence {
        Some(sentence) => out.report(&answer, |_| sentence),
        None => out.value(&answer),
    }
}

enum Wrote {
    Heartbeat,
    Report,
    Hold(String),
    Release(String),
    Nothing,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_source_is_told_by_what_it_keeps_and_the_plugin_installed_for_it() {
        let kept = json!({
            "source": "crm", "plugin": "tickets", "state": true, "agreements": 2, "purged_links": 1,
        });
        assert_eq!(
            shown_words(&kept),
            "source crm keeps a state document, 2 agreements and 1 purged link.\n\
             Plugin tickets is installed, and its connector needs this when it next runs. Without it, the connector starts from nothing: it may send or bring in everything again, with older values if this came from a restored backup."
        );
        let links = json!({
            "source": "crm", "plugin": null, "state": false, "agreements": 0, "purged_links": 3,
        });
        assert_eq!(
            shown_words(&links),
            "source crm keeps 3 purged links.\n\
             Its items stay and count as your own, unless another connector claims this source. A connector that you let sync your own items can then send, change and delete them."
        );
        assert_eq!(
            cleared_words(&links),
            "deleted 3 purged links of source crm; its items stay"
        );
        assert_eq!(
            kept_clear_command(
                "-it's",
                [
                    "marfa",
                    "--profile=work",
                    "--key",
                    "k",
                    "plugins",
                    "remove",
                    "x"
                ]
                .map(OsString::from)
            ),
            r"marfa --profile work connectors kept clear -- '-it'\''s'"
        );
        let none = json!({ "state": false, "agreements": 0, "purged_links": 0 });
        assert_eq!(kept_words(&none), None);
    }
}
