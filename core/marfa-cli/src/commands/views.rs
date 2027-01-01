use std::path::PathBuf;

use clap::{Args, Subcommand};
use serde_json::{Map, Value, json};

use super::items::{self, IdempotencyArgs};
use super::{PageArgs, asked_or_own_zone, filter_zone, object, read_text};
use crate::error::CliError;
use crate::output::Printer;
use crate::remote::Remote;
use crate::remote::request::Request;

/// Views: saved lists of items, held as `system.view` and shared by every
/// app. Writing one needs write on `system.view`, and reading one read.
#[derive(Debug, Subcommand)]
pub enum ViewsCommand {
    /// Create a view, as a `system.view`.
    Create(CreateArgs),
    /// Change a view's settings, each named one replaced whole.
    Update(UpdateArgs),
    /// Delete a view at once, with no bin.
    Delete {
        /// The view's `system.view` id.
        id: String,
        #[command(flatten)]
        idempotency: IdempotencyArgs,
    },
    /// One view by id, read through the item operations; an id that holds
    /// another type is refused.
    Get {
        /// The view's `system.view` id.
        id: String,
    },
    /// The items a view lists on the server, in the view's sort order, a page
    /// at a time. Items of types the key cannot read are left out.
    Items {
        /// The view's `system.view` id.
        id: String,
        /// Extra to add to each item: `display`, its name and preview.
        #[arg(long, value_name = "NAME")]
        include: Vec<String>,
        /// An IANA time zone, such as `Europe/Paris`, for dates relative to
        /// today in the view's filter, such as `today-7`. This computer's own
        /// zone if not given, not UTC, so a script that needs the same day
        /// everywhere names one, such as `--time-zone UTC`. With `--cursor`,
        /// name the zone the first page was read in if this computer's zone
        /// has changed since.
        #[arg(long, value_name = "ZONE")]
        time_zone: Option<String>,
        #[command(flatten)]
        page: PageArgs,
    },
    /// A view's groups on the server, each with the count of items the view
    /// lists to the key, in the view's group order and without its hidden
    /// groups.
    Groups {
        /// The view's `system.view` id.
        id: String,
        /// An IANA time zone, such as `Europe/Paris`, for date buckets and for
        /// dates relative to today in the view's filter. A whole day, such as
        /// an all-day event, is on its date in the item's own time zone. This
        /// computer's own zone if not given, not UTC, so a script that needs
        /// the same groups everywhere names one, such as `--time-zone UTC`.
        #[arg(long, value_name = "ZONE")]
        time_zone: Option<String>,
    },
}

/// A view's settings, from a JSON document and from flags laid over it.
#[derive(Debug, Default, Args)]
pub struct SettingsArgs {
    /// A file holding the settings as a JSON object; `-` reads stdin.
    #[arg(long, value_name = "PATH", conflicts_with = "body")]
    pub file: Option<PathBuf>,
    /// The settings as a JSON object, inline.
    #[arg(long, value_name = "JSON")]
    pub body: Option<String>,
    /// The view's name.
    #[arg(long)]
    pub title: Option<String>,
    /// Which items the view lists, as a JSON object: `types`, `tier`,
    /// `state`, `filter` and `beneath`.
    #[arg(long, value_name = "JSON")]
    pub query: Option<String>,
    /// The keys the view sorts by, as a JSON array of `{"by", "direction"}`
    /// objects, first key first.
    #[arg(long, value_name = "JSON")]
    pub sort: Option<String>,
    /// How the view groups its items, as a JSON object: `by` (a field,
    /// `source`, `status_group`, `edge[<type>]` or `backref[<type>]`), and
    /// optionally `bucket` (`day`, `week`, `month`, `year`, or `presence` for
    /// whether a value is set), `order` and `hidden`. `null` removes the
    /// grouping, on a change.
    #[arg(long, value_name = "JSON")]
    pub group: Option<String>,
}

impl SettingsArgs {
    pub fn read(&self) -> Result<Map<String, Value>, CliError> {
        let mut settings = match (&self.file, &self.body) {
            (Some(path), _) => object(&read_text(path)?, "--file")?,
            (None, Some(body)) => object(body, "--body")?,
            (None, None) => Map::new(),
        };
        let mut flags = Map::new();
        if let Some(title) = &self.title {
            flags.insert("title".into(), json!(title));
        }
        if let Some(query) = &self.query {
            flags.insert("query".into(), Value::Object(object(query, "--query")?));
        }
        if let Some(sort) = &self.sort {
            flags.insert("sort".into(), array(sort, "--sort")?);
        }
        if let Some(group) = &self.group {
            let value = if group.trim() == "null" {
                Value::Null
            } else {
                Value::Object(object(group, "--group")?)
            };
            flags.insert("group".into(), value);
        }
        for (key, value) in flags {
            if settings.contains_key(&key) {
                return Err(CliError::Invalid(format!(
                    "the setting {key:?} was given both in the JSON and as a flag"
                )));
            }
            settings.insert(key, value);
        }
        Ok(settings)
    }
}

fn array(text: &str, flag: &str) -> Result<Value, CliError> {
    marfa_core::refuse_inexact_integers(text)?;
    match serde_json::from_str::<Value>(text) {
        Ok(value @ Value::Array(_)) => Ok(value),
        Ok(_) => Err(CliError::Invalid(format!("{flag} takes a JSON array"))),
        Err(error) => Err(CliError::Invalid(format!("{flag} is not JSON: {error}"))),
    }
}

#[derive(Debug, Default, Args)]
pub struct CreateArgs {
    #[command(flatten)]
    pub settings: SettingsArgs,
    #[command(flatten)]
    pub idempotency: IdempotencyArgs,
}

#[derive(Debug, Default, Args)]
pub struct UpdateArgs {
    /// The view's `system.view` id.
    pub id: String,
    /// The version the change was based on.
    #[arg(long)]
    pub version: i64,
    #[command(flatten)]
    pub settings: SettingsArgs,
    #[command(flatten)]
    pub idempotency: IdempotencyArgs,
}

pub fn create_request(args: &CreateArgs) -> Result<Request, CliError> {
    let body = args.settings.read()?;
    Ok(args
        .idempotency
        .apply(Request::post(&["views"]).json(Value::Object(body))))
}

pub fn update_request(args: &UpdateArgs) -> Result<Request, CliError> {
    let mut body = args.settings.read()?;
    body.insert("version".into(), Value::from(args.version));
    Ok(args
        .idempotency
        .apply(Request::patch(&["views", &args.id]).json(Value::Object(body))))
}

pub fn delete_request(id: &str, idempotency: &IdempotencyArgs) -> Request {
    idempotency.apply(Request::delete(&["views", id]))
}

pub fn get_request(id: &str) -> Request {
    Request::get(&["items", id])
}

pub fn items_request(
    id: &str,
    include: &[String],
    time_zone: Option<String>,
    page: &PageArgs,
) -> Request {
    Request::get(&["views", id, "items"])
        .query_list("include", include)
        .query_opt("time_zone", time_zone)
        .query_opt("limit", page.limit.map(|limit| limit.to_string()))
        .query_opt("cursor", page.cursor.clone())
}

pub fn groups_request(id: &str, time_zone: Option<&str>) -> Result<Request, CliError> {
    Ok(Request::get(&["views", id, "groups"]).query("time_zone", asked_or_own_zone(time_zone)?))
}

/// The zone a read of a view's items sends, by [`filter_zone`]'s rule for the filter the view holds.
pub fn items_zone(
    id: &str,
    asked: Option<&str>,
    remote: &Remote,
) -> Result<Option<String>, CliError> {
    if let Some(zone) = asked {
        return Ok(Some(zone.to_string()));
    }
    let view = remote.json(&items::get_request(id, &[]))?;
    let filter = view.pointer("/item/properties/query/filter");
    filter_zone(None, filter.and_then(Value::as_str))
}

pub fn run(command: ViewsCommand, remote: &Remote, out: &Printer) -> Result<(), CliError> {
    let request = match &command {
        ViewsCommand::Create(args) => create_request(args)?,
        ViewsCommand::Update(args) => update_request(args)?,
        ViewsCommand::Delete { id, idempotency } => delete_request(id, idempotency),
        ViewsCommand::Items {
            id,
            include,
            time_zone,
            page,
        } => {
            let zone = items_zone(id, time_zone.as_deref(), remote)?;
            items_request(id, include, zone, page)
        }
        ViewsCommand::Get { id } => get_request(id),
        ViewsCommand::Groups { id, time_zone } => groups_request(id, time_zone.as_deref())?,
    };
    let all = matches!(&command, ViewsCommand::Items { page, .. } if page.all);
    let answer = if matches!(command, ViewsCommand::Items { .. }) {
        super::displayed(remote, &request, all, out)?
    } else {
        remote.pages(&request, all)?
    };
    if let ViewsCommand::Get { id } = &command
        && answer.pointer("/item/type").and_then(Value::as_str) != Some("system.view")
    {
        return Err(CliError::Invalid(format!("{id} is not a view")));
    }
    match &command {
        ViewsCommand::Create(_) => {
            out.report(&answer, |answer| super::said::item("created view", answer))
        }
        ViewsCommand::Update(_) => {
            out.report(&answer, |answer| super::said::item("updated view", answer))
        }
        ViewsCommand::Delete { id, .. } => out.report(&answer, |_| format!("removed view {id}")),
        _ => out.value(&answer),
    }
}
