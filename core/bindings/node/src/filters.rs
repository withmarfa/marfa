//! The listing grammar's `filter` as values: an app builds a filter, and
//! edits a saved one, without writing the server's grammar by hand. A model
//! crosses as the JSON form `conformance/fixtures/filter-expressions.json`
//! holds.

use napi::bindgen_prelude::*;
use napi_derive::napi;

use crate::failure;

fn not_a_model(error: serde_json::Error) -> Error {
    Error::new(Status::InvalidArg, format!("not a filter model: {error}"))
}

#[napi(
    ts_type = "{ kind: \"system\"; name: \"state\" | \"type\" | \"source\" | \"occurred_at\" | \"created_at\" | \"updated_at\" | \"tier\" | \"version\" | \"id\" | \"source_id\" } | { kind: \"property\"; name: string } | { kind: \"member\"; field: string; member: string } | { kind: \"tags\" } | { kind: \"status_group\" } | { kind: \"part\" } | { kind: \"edge\"; edge_type: string; direction: \"outbound\" | \"backref\" }"
)]
pub type FilterField = serde_json::Value;

#[napi(
    ts_type = "\"eq\" | \"neq\" | \"gt\" | \"gte\" | \"lt\" | \"lte\" | \"contains\" | \"starts_with\" | \"in\" | \"exists\" | \"not_exists\""
)]
pub type FilterOperator = serde_json::Value;

/// A list is the value of an `in` condition.
#[napi(ts_type = "string | number | boolean | (string | number | boolean)[]")]
pub type FilterValue = serde_json::Value;

/// A condition, or conditions in parentheses. A group holds conditions only.
#[napi(
    ts_type = "{ kind: \"condition\"; field: FilterField; operator: FilterOperator; value?: FilterValue } | { kind: \"group\"; join: \"all\" | \"any\"; conditions: FilterNode[] }"
)]
pub type FilterNode = serde_json::Value;

#[napi(ts_type = "{ join: \"all\" | \"any\"; conditions: FilterNode[] }")]
pub type FilterExpression = serde_json::Value;

/// The expression's text in the listing grammar, thrown as the server's `validation_error` where the server would refuse it.
#[napi]
pub fn encode_filter(env: Env, expression: FilterExpression) -> Result<String> {
    serde_json::from_value::<marfa_core::FilterExpression>(expression)
        .map_err(not_a_model)?
        .encode()
        .map_err(|error| failure(env, error.into()))
}

/// The expression a text in the listing grammar holds, thrown as the server's `validation_error`, with its message, where the server refuses it.
#[napi]
pub fn decode_filter(env: Env, text: String) -> Result<FilterExpression> {
    let expression =
        marfa_core::FilterExpression::decode(&text).map_err(|error| failure(env, error.into()))?;
    serde_json::to_value(expression).map_err(|error| Error::from_reason(error.to_string()))
}

/// The operators the grammar takes on a field.
#[napi(ts_return_type = "FilterOperator[]")]
pub fn filter_operators(field: FilterField) -> Result<serde_json::Value> {
    let operators = serde_json::from_value::<marfa_core::FilterField>(field)
        .map_err(not_a_model)?
        .operators();
    serde_json::to_value(operators).map_err(|error| Error::from_reason(error.to_string()))
}
