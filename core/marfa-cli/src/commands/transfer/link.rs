use marfa_transfer::{Link, LinkSpec, Registry};
use serde_json::Value;

use crate::error::CliError;
use crate::remote::Remote;
use crate::remote::request::Request;

// Read before anything is asked of the instance, so a mistake is a usage error.
pub fn specs(values: &[String]) -> Result<Vec<LinkSpec>, CliError> {
    marfa_transfer::link_specs(values).map_err(CliError::Usage)
}

fn rows(page: &Value) -> Result<&Vec<Value>, CliError> {
    page.get("data").and_then(Value::as_array).ok_or_else(|| {
        CliError::Invalid("the instance's list was not what the API describes".into())
    })
}

pub fn resolve(
    specs: &[LinkSpec],
    from_type: &str,
    remote: &Remote,
) -> Result<Vec<Link>, CliError> {
    if specs.is_empty() {
        return Ok(Vec::new());
    }
    let types = remote.pages(&Request::get(&["types"]), true)?;
    let edge_types = remote.pages(&Request::get(&["edge-types"]), true)?;
    let registry = Registry::new(rows(&types)?, rows(&edge_types)?.clone());
    let mut fields_of = |type_id: &str| {
        super::target::type_fields(remote, type_id).map_err(|error| error.to_string())
    };
    marfa_transfer::resolve_links(specs, from_type, &registry, &mut fields_of)
        .map_err(CliError::Invalid)
}
