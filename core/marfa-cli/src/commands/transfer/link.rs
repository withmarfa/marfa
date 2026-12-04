use std::collections::{BTreeSet, HashMap};

use marfa_rules::catalog::{Lineage, lineage_of};
use marfa_transfer::{Link, LinkBy};
use serde_json::{Map, Value, json};

use crate::error::CliError;
use crate::remote::Remote;
use crate::remote::request::Request;

const SHAPE: &str =
    "--link takes HEADER=EDGE_TYPE:TARGET, where TARGET is a type, TYPE/FIELD or import:TYPE/NAME";

const MATCHED_KINDS: [&str; 10] = [
    "string", "status", "enum", "number", "integer", "boolean", "url", "email", "date", "datetime",
];

#[derive(Debug, PartialEq, Eq)]
enum Named {
    Title,
    Field(String),
    Source(String),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Spec {
    header: String,
    edge_type: String,
    type_id: String,
    by: Named,
}

// Read before anything is asked of the instance, so a mistake is a usage error.
pub fn specs(values: &[String]) -> Result<Vec<Spec>, CliError> {
    values.iter().map(|value| spec(value)).collect()
}

fn spec(value: &str) -> Result<Spec, CliError> {
    let wrong = || CliError::Usage(format!("{SHAPE}, and \"{value}\" is not"));
    // A header can hold an equals sign, and nothing after the last one can.
    let (header, rest) = value.rsplit_once('=').ok_or_else(wrong)?;
    let (edge_type, target) = rest.split_once(':').ok_or_else(wrong)?;
    let (type_id, by) = if let Some(import) = target.strip_prefix("import:") {
        let (type_id, name) = import.split_once('/').ok_or_else(wrong)?;
        if name.is_empty() {
            return Err(wrong());
        }
        (type_id, Named::Source(target.to_string()))
    } else {
        match target.split_once('/') {
            Some((_, "")) => return Err(wrong()),
            Some((type_id, field)) => (type_id, Named::Field(field.to_string())),
            None => (target, Named::Title),
        }
    };
    if header.is_empty() || edge_type.is_empty() || type_id.is_empty() {
        return Err(wrong());
    }
    Ok(Spec {
        header: header.to_string(),
        edge_type: edge_type.to_string(),
        type_id: type_id.to_string(),
        by,
    })
}

fn invalid(message: String) -> CliError {
    CliError::Invalid(message)
}

fn listed(value: &Value, field: &str) -> Vec<String> {
    value
        .get(field)
        .and_then(Value::as_array)
        .map(|held| {
            held.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn rows(page: &Value) -> Result<&Vec<Value>, CliError> {
    page.get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("the instance's list was not what the API describes".into()))
}

struct Registry {
    types: HashMap<String, Map<String, Value>>,
    edge_types: Vec<Value>,
}

impl Registry {
    fn read(remote: &Remote) -> Result<Registry, CliError> {
        let types = remote.pages(&Request::get(&["types"]), true)?;
        let edge_types = remote.pages(&Request::get(&["edge-types"]), true)?;
        Ok(Registry {
            types: rows(&types)?
                .iter()
                .filter_map(|held| {
                    let id = held.get("id")?.as_str()?.to_string();
                    Some((id, held.as_object()?.clone()))
                })
                .collect(),
            edge_types: rows(&edge_types)?.clone(),
        })
    }

    fn lineage(&self, type_id: &str) -> Option<Lineage> {
        lineage_of(&self.types, type_id)
    }

    fn edge_type(&self, name: &str) -> Result<&Value, CliError> {
        let text =
            |held: &Value, field: &str| held.get(field).and_then(Value::as_str).map(str::to_string);
        if let Some(held) = self
            .edge_types
            .iter()
            .find(|held| text(held, "id").as_deref() == Some(name))
        {
            return Ok(held);
        }
        match self
            .edge_types
            .iter()
            .find(|held| text(held, "reverse_name").as_deref() == Some(name))
            .and_then(|held| text(held, "id"))
        {
            Some(id) => Err(invalid(format!(
                "\"{name}\" is the name the edge type {id} goes by from its other end, and an import links from each item to the one its cell names. Link with an edge type that reads that way, or write these edges with marfa edges bulk."
            ))),
            None => Err(invalid(format!("no edge type \"{name}\" is registered"))),
        }
    }
}

fn matched_definition(remote: &Remote, type_id: &str, field: &str) -> Result<Value, CliError> {
    let fields = super::target::type_fields(remote, type_id)?;
    let Some(definition) = fields.get(field) else {
        return Err(invalid(format!(
            "the type {type_id} has no field \"{field}\"; its fields are: {}",
            fields.keys().cloned().collect::<Vec<_>>().join(", ")
        )));
    };
    let mut definition = definition.clone();
    if definition.get("type").and_then(Value::as_str) == Some("array") {
        let items = definition.get("items_type").cloned().unwrap_or(Value::Null);
        definition = json!({ "type": items });
    }
    let kind = definition
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !MATCHED_KINDS.contains(&kind) {
        return Err(invalid(format!(
            "the field \"{field}\" of {type_id} is not one a cell can name an item by"
        )));
    }
    Ok(definition)
}

pub fn resolve(specs: &[Spec], from_type: &str, remote: &Remote) -> Result<Vec<Link>, CliError> {
    if specs.is_empty() {
        return Ok(Vec::new());
    }
    let registry = Registry::read(remote)?;
    let from = registry
        .lineage(from_type)
        .ok_or_else(|| invalid(format!("no type \"{from_type}\" is registered")))?;
    specs
        .iter()
        .map(|spec| {
            let edge_type = &spec.edge_type;
            let kind = registry.edge_type(edge_type)?;
            let required = kind
                .get("property_schema")
                .and_then(Value::as_object)
                .is_some_and(|properties| {
                    properties
                        .values()
                        .any(|property| property.get("required") == Some(&Value::Bool(true)))
                });
            if required || edge_type == "in-folder" {
                return Err(invalid(format!(
                    "an edge of type {edge_type} needs properties, which an import does not write"
                )));
            }
            let from_constraints = listed(kind, "from_type_constraints");
            if from.admitted_by(&from_constraints) == Some(false) {
                return Err(invalid(format!(
                    "edges of type {edge_type} start from {}, not from {from_type}",
                    from_constraints.join(", ")
                )));
            }
            let target = &spec.type_id;
            if registry.lineage(target).is_none() {
                return Err(invalid(format!("no type \"{target}\" is registered")));
            }
            let hidden = ["app.", "system."]
                .iter()
                .any(|root| target.starts_with(root));
            if hidden && !matches!(spec.by, Named::Field(_)) {
                return Err(invalid(format!(
                    "a lookup by title or by source id leaves out app and system items: match {target} on a field, as {target}/FIELD"
                )));
            }
            let within: BTreeSet<String> = registry
                .types
                .keys()
                .filter(|held| {
                    registry
                        .lineage(held)
                        .is_some_and(|lineage| lineage.ancestors.contains(target))
                })
                .cloned()
                .collect();
            let to_constraints = listed(kind, "to_type_constraints");
            let admitted: BTreeSet<String> = within
                .iter()
                .filter(|held| {
                    registry
                        .lineage(held)
                        .and_then(|lineage| lineage.admitted_by(&to_constraints))
                        == Some(true)
                })
                .cloned()
                .collect();
            if admitted.is_empty() {
                return Err(invalid(format!(
                    "edges of type {edge_type} link to {}, not to {target}",
                    to_constraints.join(", ")
                )));
            }
            let cardinality = kind
                .get("cardinality")
                .and_then(Value::as_str)
                .unwrap_or_default();
            Ok(Link {
                header: spec.header.clone(),
                edge_type: edge_type.clone(),
                type_id: target.clone(),
                by: match &spec.by {
                    Named::Title => LinkBy::Title,
                    Named::Source(source) => LinkBy::Source {
                        source: source.clone(),
                    },
                    Named::Field(field) => LinkBy::Field {
                        name: field.clone(),
                        definition: matched_definition(remote, target, field)?,
                    },
                },
                within,
                admitted,
                one_from: matches!(cardinality, "one-to-one" | "many-to-one"),
                one_to: matches!(cardinality, "one-to-one" | "one-to-many"),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(value: &str) -> (String, String, String, Named) {
        let spec = spec(value).unwrap();
        (spec.header, spec.edge_type, spec.type_id, spec.by)
    }

    #[test]
    fn a_link_names_a_header_an_edge_type_and_how_to_find_the_item() {
        let parts = |header: &str, edge: &str, kind: &str, by| {
            (header.to_string(), edge.to_string(), kind.to_string(), by)
        };
        assert_eq!(
            named("Company=works-at:core.entity"),
            parts("Company", "works-at", "core.entity", Named::Title)
        );
        assert_eq!(
            named("a=b=about:user.company/domain"),
            parts(
                "a=b",
                "about",
                "user.company",
                Named::Field("domain".into())
            )
        );
        assert_eq!(
            named("Ref=about:import:user.project/list"),
            parts(
                "Ref",
                "about",
                "user.project",
                Named::Source("import:user.project/list".into())
            )
        );
        for wrong in [
            "Company",
            "Company=about",
            "=about:core.note",
            "C=:core.note",
            "C=about:",
            "C=about:core.note/",
            "C=about:import:core.note",
            "C=about:import:core.note/",
        ] {
            assert!(matches!(spec(wrong), Err(CliError::Usage(_))), "{wrong}");
        }
    }
}
