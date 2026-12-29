use clap::{Args, Subcommand};
use serde_json::{Map, Value, json};

use super::items::IdempotencyArgs;
use super::transfer;
use super::{BodySource, PageArgs, asked_or_own_zone, insert_opt, object};
use crate::error::CliError;
use crate::output::Printer;
use crate::remote::Remote;
use crate::remote::request::Request;
use crate::values::SortDirection;

#[derive(Debug, Subcommand)]
pub enum RowsCommand {
    /// One page of a table's rows, in the table's own order unless a sort is
    /// given, and by id for a table that names none. Pass the answer's
    /// `next_cursor` as `--cursor` for the next page.
    List(ListArgs),
    /// One row of a table.
    Get {
        /// The item id.
        #[arg(value_name = "ID")]
        item: String,
        /// The table name.
        table: String,
        /// The row id.
        row: String,
        /// Only these columns, as a comma-separated list such as
        /// `amount,memo`. The row's `id`, `updated_at` and `version` always
        /// come back.
        #[arg(long)]
        columns: Option<String>,
    },
    /// Apply a batch of `put`, `patch` and `delete` operations to a table,
    /// all of them or none. The batch is a JSON object holding `operations`,
    /// up to 1000, applied in order. A `delete` may name the `version` of the
    /// row that was read, and the batch is refused if the row has changed
    /// since.
    Write {
        /// The item id.
        #[arg(value_name = "ID")]
        item: String,
        /// The table name.
        table: String,
        #[command(flatten)]
        body: BodySource,
        #[command(flatten)]
        idempotency: IdempotencyArgs,
    },
    /// Write one whole row: create it, or replace the row `--id` names.
    Put {
        /// The item id.
        #[arg(value_name = "ID")]
        item: String,
        /// The table name.
        table: String,
        /// The row id to write; the server makes one when it is left out.
        #[arg(long)]
        id: Option<String>,
        /// The row's values as a JSON object, keyed by column.
        #[arg(long, value_name = "JSON")]
        values: String,
        #[command(flatten)]
        idempotency: IdempotencyArgs,
    },
    /// Set the columns named on one row, leaving the others as they are.
    /// A `null` value clears a column.
    Patch {
        /// The item id.
        #[arg(value_name = "ID")]
        item: String,
        /// The table name.
        table: String,
        /// The row id.
        row: String,
        /// The values to set as a JSON object, keyed by column.
        #[arg(long, value_name = "JSON")]
        values: String,
        #[command(flatten)]
        idempotency: IdempotencyArgs,
    },
    /// Delete one or more rows, all of them or none. A row that is not there
    /// is answered `absent`.
    Delete {
        /// The item id.
        #[arg(value_name = "ID")]
        item: String,
        /// The table name.
        table: String,
        /// One or more row ids.
        #[arg(required = true)]
        rows: Vec<String>,
        #[command(flatten)]
        idempotency: IdempotencyArgs,
    },
    /// How many rows a filter selects, and the total of each column that
    /// names `adds_up`.
    Totals {
        /// The item id.
        #[arg(value_name = "ID")]
        item: String,
        /// The table name.
        table: String,
        /// Only the rows this expression matches, in the server's filter
        /// grammar, where `values.<column>` names a column. Unset totals
        /// every row.
        #[arg(long)]
        filter: Option<String>,
    },
    /// The totals `rows totals` answers, and the same totals for each group
    /// of rows that share a column's value, or the start of a date's day,
    /// week, month or year. A second `--group` groups the rows of each group
    /// of the first.
    Groups(GroupsArgs),
    /// One page of the batches a table's change log holds, newest first, with
    /// how many rows each changed and the batch it undid. Pass the answer's
    /// `next_cursor` as `--cursor` for the next page.
    Batches {
        /// The item id.
        #[arg(value_name = "ID")]
        item: String,
        /// The table name.
        table: String,
        #[command(flatten)]
        page: PageArgs,
    },
    /// Put back every row a batch changed as it was before the batch, all of
    /// them or none, as a new batch. Undo an undo to redo it.
    Undo {
        /// The item id.
        #[arg(value_name = "ID")]
        item: String,
        /// The table name.
        table: String,
        /// The batch id, as a write or `rows batches` answers it.
        batch: String,
        #[command(flatten)]
        idempotency: IdempotencyArgs,
    },
    /// Read a CSV, TSV, JSON, JSON Lines or Excel file and write its rows
    /// into a table, or into a new table that `--new-table` makes. Shows
    /// what would change first and asks before it saves, or saves at once
    /// with `--yes`. With `--json`, or without a terminal, and without
    /// `--yes`, nothing is saved.
    Import(transfer::RowsImportArgs),
    /// Write a table's rows to a file, as CSV, TSV, JSON or JSON Lines,
    /// which `rows import` reads back as it is.
    Export(transfer::RowsExportArgs),
}

#[derive(Debug, Default, Args)]
pub struct ListArgs {
    /// The item id.
    #[arg(value_name = "ID")]
    pub item: String,
    /// The table name.
    pub table: String,
    /// Only the rows this expression matches, in the server's filter grammar,
    /// where `values.<column>` names a column, and `id` and `updated_at` are
    /// the row's own.
    #[arg(long)]
    pub filter: Option<String>,
    /// What to order by: `id`, `updated_at` or `values.<column>`. The default
    /// is the table's own order, or `id` for a table that names none.
    #[arg(long, value_name = "FIELD")]
    pub sort: Option<String>,
    /// `asc` or `desc`; the server's default is `asc`.
    #[arg(long)]
    pub direction: Option<SortDirection>,
    /// Only these columns of each row, as a comma-separated list such as
    /// `amount,memo`. A row's `id`, `updated_at` and `version` always come
    /// back, and `--filter` and `--sort` may still name any column.
    #[arg(long)]
    pub columns: Option<String>,
    #[command(flatten)]
    pub page: PageArgs,
}

/// A `--columns` list as the server splits it: every comma ends an entry.
pub fn named_columns(columns: Option<&str>) -> Option<Vec<String>> {
    columns.map(|columns| columns.split(',').map(str::to_owned).collect())
}

#[derive(Debug, Args)]
pub struct GroupsArgs {
    /// The item id.
    #[arg(value_name = "ID")]
    pub item: String,
    /// The table name.
    pub table: String,
    /// A column to group by, as `values.<column>`, or `values.<column>:<bucket>`
    /// to group a date or datetime column by `day`, `week`, `month` or
    /// `year`. Weeks start on Monday. Give it once or twice.
    #[arg(long = "group", value_name = "FIELD", required = true)]
    pub groups: Vec<String>,
    /// Only the rows this expression matches, in the server's filter grammar,
    /// where `values.<column>` names a column.
    #[arg(long)]
    pub filter: Option<String>,
    /// The IANA time zone in which a datetime falls on a date, such as
    /// `Europe/Paris`. This computer's own zone if not given, not UTC, so a
    /// script that needs the same groups everywhere names one, such as
    /// `--time-zone UTC`.
    #[arg(long, value_name = "ZONE")]
    pub time_zone: Option<String>,
}

impl GroupsArgs {
    pub fn body(&self, time_zone: Option<String>) -> Map<String, Value> {
        let group: Vec<Value> = self
            .groups
            .iter()
            .map(|given| match given.rsplit_once(':') {
                Some((by, bucket)) => json!({ "by": by, "bucket": bucket }),
                None => json!({ "by": given }),
            })
            .collect();
        let mut body = Map::new();
        body.insert("group".into(), Value::Array(group));
        insert_opt(&mut body, "filter", self.filter.clone());
        insert_opt(&mut body, "time_zone", time_zone);
        body
    }
}

pub fn groups_request(args: &GroupsArgs) -> Result<Request, CliError> {
    let time_zone = asked_or_own_zone(args.time_zone.as_deref())?;
    Ok(
        Request::post(&["items", &args.item, "tables", &args.table, "groups"])
            .json(Value::Object(args.body(Some(time_zone))))
            .reading(),
    )
}

pub fn list_request(args: &ListArgs) -> Request {
    Request::get(&["items", &args.item, "tables", &args.table, "rows"])
        .query_opt("filter", args.filter.clone())
        .query_opt("sort", args.sort.clone())
        .query_opt("direction", args.direction.map(SortDirection::as_str))
        .query_opt("columns", args.columns.clone())
        .query_opt("limit", args.page.limit.map(|limit| limit.to_string()))
        .query_opt("cursor", args.page.cursor.clone())
}

pub fn get_request(item: &str, table: &str, row: &str, columns: Option<&str>) -> Request {
    Request::get(&["items", item, "tables", table, "rows", row])
        .query_opt("columns", columns.map(str::to_owned))
}

pub fn write_request(item: &str, table: &str, batch: Value) -> Result<Request, CliError> {
    let Some(operations) = batch.get("operations").filter(|_| batch.is_object()) else {
        return Err(CliError::Invalid(
            "a batch is a JSON object holding `operations`, a list of put, patch and delete operations"
                .into(),
        ));
    };
    if !operations.is_array() {
        return Err(CliError::Invalid("`operations` is a list".into()));
    }
    Ok(Request::post(&["items", item, "tables", table, "rows"]).json(batch))
}

fn one_operation(item: &str, table: &str, operation: Value) -> Result<Request, CliError> {
    write_request(item, table, json!({ "operations": [operation] }))
}

pub fn put_request(
    item: &str,
    table: &str,
    id: Option<&str>,
    values: &str,
) -> Result<Request, CliError> {
    let mut operation = json!({ "op": "put", "values": object(values, "--values")? });
    if let Some(id) = id {
        operation["id"] = json!(id);
    }
    one_operation(item, table, operation)
}

pub fn patch_request(
    item: &str,
    table: &str,
    row: &str,
    values: &str,
) -> Result<Request, CliError> {
    one_operation(
        item,
        table,
        json!({ "op": "patch", "id": row, "values": object(values, "--values")? }),
    )
}

pub fn delete_request(item: &str, table: &str, rows: &[String]) -> Result<Request, CliError> {
    let operations: Vec<Value> = rows
        .iter()
        .map(|row| json!({ "op": "delete", "id": row }))
        .collect();
    write_request(item, table, json!({ "operations": operations }))
}

pub fn totals_request(item: &str, table: &str, filter: Option<&str>) -> Request {
    Request::get(&["items", item, "tables", table, "totals"])
        .query_opt("filter", filter.map(str::to_string))
}

pub fn batches_request(item: &str, table: &str, page: &PageArgs) -> Request {
    Request::get(&["items", item, "tables", table, "batches"])
        .query_opt("limit", page.limit.map(|limit| limit.to_string()))
        .query_opt("cursor", page.cursor.clone())
}

pub fn undo_request(item: &str, table: &str, batch: &str) -> Request {
    Request::post(&["items", item, "tables", table, "batches", batch, "undo"])
}

pub fn for_one_row(error: CliError) -> CliError {
    let CliError::Refused {
        status,
        code,
        message,
        retry_after_seconds,
        mut details,
        request_id,
    } = error
    else {
        return error;
    };
    let message = strip_batch_place(&message).unwrap_or(message);
    if let Some(Value::Object(map)) = details.as_deref_mut() {
        map.remove("operation");
        if let Some(Value::Array(errors)) = map.get_mut("errors") {
            for entry in errors.iter_mut().filter_map(Value::as_object_mut) {
                let path = entry.get("path").and_then(Value::as_str);
                match path.map(|path| path.strip_prefix("/operations/0")) {
                    Some(Some("")) => {
                        entry.remove("path");
                    }
                    Some(Some(rest)) if rest.starts_with('/') => {
                        entry.insert("path".into(), json!(rest));
                    }
                    _ => {}
                }
            }
        }
    }
    CliError::Refused {
        status,
        code,
        message,
        retry_after_seconds,
        details,
        request_id,
    }
}

fn strip_batch_place(message: &str) -> Option<String> {
    let rest = message.strip_prefix("operations.0")?;
    rest.strip_prefix(": ")
        .or_else(|| rest.strip_prefix('.'))
        .map(str::to_string)
}

pub fn run(command: RowsCommand, remote: &Remote, out: &Printer) -> Result<(), CliError> {
    let command = match command {
        RowsCommand::Export(args) => return transfer::rows_export(args, remote, out),
        command => command,
    };
    let one_row = matches!(command, RowsCommand::Put { .. } | RowsCommand::Patch { .. });
    let request = match &command {
        RowsCommand::List(args) => list_request(args),
        RowsCommand::Get {
            item,
            table,
            row,
            columns,
        } => get_request(item, table, row, columns.as_deref()),
        RowsCommand::Write {
            item,
            table,
            body,
            idempotency,
        } => idempotency.apply(write_request(item, table, body.read()?)?),
        RowsCommand::Put {
            item,
            table,
            id,
            values,
            idempotency,
        } => idempotency.apply(put_request(item, table, id.as_deref(), values)?),
        RowsCommand::Patch {
            item,
            table,
            row,
            values,
            idempotency,
        } => idempotency.apply(patch_request(item, table, row, values)?),
        RowsCommand::Delete {
            item,
            table,
            rows,
            idempotency,
        } => idempotency.apply(delete_request(item, table, rows)?),
        RowsCommand::Totals {
            item,
            table,
            filter,
        } => totals_request(item, table, filter.as_deref()),
        RowsCommand::Groups(args) => groups_request(args)?,
        RowsCommand::Batches { item, table, page } => batches_request(item, table, page),
        RowsCommand::Undo {
            item,
            table,
            batch,
            idempotency,
        } => idempotency.apply(undo_request(item, table, batch)),
        RowsCommand::Import(_) | RowsCommand::Export(_) => {
            unreachable!(
                "an import ends in an exit code and an export in a file, both handled first"
            )
        }
    };
    let all = match &command {
        RowsCommand::List(args) => args.page.all,
        RowsCommand::Batches { page, .. } => page.all,
        _ => false,
    };
    let answer = remote
        .pages(&request, all)
        .map_err(|error| if one_row { for_one_row(error) } else { error })?;
    let table = match &command {
        RowsCommand::Write { table, .. }
        | RowsCommand::Put { table, .. }
        | RowsCommand::Patch { table, .. }
        | RowsCommand::Delete { table, .. }
        | RowsCommand::Undo { table, .. } => Some(table),
        _ => None,
    };
    match table {
        Some(table) => out.report(&answer, |answer| super::said::rows(table, answer)),
        None => out.value(&answer),
    }
}
