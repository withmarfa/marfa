//! What an import or an export writes to or reads from, read from the
//! instance: a table's columns or a type's fields.

use marfa_rules::schema::{OWN_COLUMNS, OWN_TABLE, OWN_TABLE_TYPE};
use serde_json::{Map, Value};

use crate::error::CliError;
use crate::remote::Remote;
use crate::remote::request::Request;

fn invalid(message: String) -> CliError {
    CliError::Invalid(message)
}

pub fn table_columns(
    remote: &Remote,
    item: &str,
    table: &str,
) -> Result<Map<String, Value>, CliError> {
    let detail = remote.json(&Request::get(&["items", item]))?;
    let held = detail.get("item").unwrap_or(&detail);
    let type_id = held
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("the instance's answer for the item names no type".into()))?;
    let definition = remote.json(&Request::get(&["types", type_id]))?;
    if let Some(columns) = definition
        .pointer(&format!("/tables/{table}/columns"))
        .and_then(Value::as_object)
    {
        return Ok(columns.clone());
    }
    if type_id == OWN_TABLE_TYPE
        && table == OWN_TABLE
        && let Some(columns) = held
            .pointer(&format!("/properties/{OWN_COLUMNS}"))
            .and_then(Value::as_object)
    {
        return Ok(columns.clone());
    }
    let mut declared: Vec<String> = definition
        .get("tables")
        .and_then(Value::as_object)
        .map(|tables| tables.keys().cloned().collect())
        .unwrap_or_default();
    if type_id == OWN_TABLE_TYPE {
        declared.push(OWN_TABLE.to_string());
    }
    Err(invalid(if declared.is_empty() {
        format!(
            "the item is of type {type_id}, which declares no table, so it holds no table named \"{table}\""
        )
    } else {
        format!(
            "the item, of type {type_id}, holds no table named \"{table}\"; its tables are: {}",
            declared.join(", ")
        )
    }))
}

pub fn type_fields(remote: &Remote, type_id: &str) -> Result<Map<String, Value>, CliError> {
    let definition = remote.json(&Request::get(&["types", type_id]))?;
    Ok(definition
        .get("fields")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default())
}
