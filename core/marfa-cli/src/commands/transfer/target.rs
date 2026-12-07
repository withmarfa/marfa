use serde_json::{Map, Value};

use crate::error::CliError;
use crate::remote::Remote;
use crate::remote::request::Request;

pub fn table_columns(
    remote: &Remote,
    item: &str,
    table: &str,
) -> Result<Map<String, Value>, CliError> {
    let detail = remote.json(&Request::get(&["items", item]))?;
    let type_id = marfa_transfer::item_type(&detail).map_err(CliError::Invalid)?;
    let definition = remote.json(&Request::get(&["types", &type_id]))?;
    marfa_transfer::table_columns(&detail, &definition, table).map_err(CliError::Invalid)
}

pub fn type_fields(remote: &Remote, type_id: &str) -> Result<Map<String, Value>, CliError> {
    let definition = remote.json(&Request::get(&["types", type_id]))?;
    Ok(marfa_transfer::type_fields(&definition))
}
