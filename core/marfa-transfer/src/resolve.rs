//! What an import needs of the instance beyond its file: the table's columns, and the links a column makes. Each takes what the API answered, so a driver of any kind reads it its own way.

use std::collections::{BTreeSet, HashMap};

use marfa_rules::catalog::{Lineage, lineage_of};
use marfa_rules::schema::{OWN_COLUMNS, OWN_TABLE, OWN_TABLE_TYPE};
use serde_json::{Map, Value, json};

use crate::link::{Link, LinkBy};

const SHAPE: &str =
    "a link takes HEADER=EDGE_TYPE:TARGET, where TARGET is a type, TYPE/FIELD or import:TYPE/NAME";

const MATCHED_KINDS: [&str; 10] = [
    "string", "status", "enum", "number", "integer", "boolean", "url", "email", "date", "datetime",
];

#[derive(Debug, PartialEq, Eq)]
enum Named {
    Title,
    Field(String),
    Source(String),
}

/// A link as it was asked for, before the registry says whether it is possible.
#[derive(Debug, PartialEq, Eq)]
pub struct LinkSpec {
    header: String,
    edge_type: String,
    type_id: String,
    by: Named,
}

impl LinkSpec {
    /// The type whose `fields` `resolve_links` reads, which is only a link matched on a field.
    pub fn field_target(&self) -> Option<&str> {
        matches!(self.by, Named::Field(_)).then_some(self.type_id.as_str())
    }
}

/// Reads each `HEADER=EDGE_TYPE:TARGET`, before anything is asked of the instance.
pub fn link_specs(values: &[String]) -> Result<Vec<LinkSpec>, String> {
    values.iter().map(|value| link_spec(value)).collect()
}

fn link_spec(value: &str) -> Result<LinkSpec, String> {
    let wrong = || format!("{SHAPE}, and \"{value}\" is not");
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
    Ok(LinkSpec {
        header: header.to_string(),
        edge_type: edge_type.to_string(),
        type_id: type_id.to_string(),
        by,
    })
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

/// The types and edge types an instance registers, as `GET /types` and `GET /edge-types` list them.
pub struct Registry {
    types: HashMap<String, Map<String, Value>>,
    edge_types: Vec<Value>,
}

impl Registry {
    pub fn new(types: &[Value], edge_types: Vec<Value>) -> Registry {
        Registry {
            types: types
                .iter()
                .filter_map(|held| {
                    let id = held.get("id")?.as_str()?.to_string();
                    Some((id, held.as_object()?.clone()))
                })
                .collect(),
            edge_types,
        }
    }

    fn lineage(&self, type_id: &str) -> Option<Lineage> {
        lineage_of(&self.types, type_id)
    }

    fn edge_type(&self, name: &str) -> Result<&Value, String> {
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
            Some(id) => Err(format!(
                "\"{name}\" is the name the edge type {id} goes by from its other end, and an import links from each item to the one its cell names. Link with an edge type that reads that way, or write these edges with marfa edges bulk."
            )),
            None => Err(format!("no edge type \"{name}\" is registered")),
        }
    }
}

/// The definition of the field a cell names an item by, from the fields of its type.
fn matched_definition(
    type_id: &str,
    field: &str,
    fields: &Map<String, Value>,
) -> Result<Value, String> {
    let Some(definition) = fields.get(field) else {
        return Err(format!(
            "the type {type_id} has no field \"{field}\"; its fields are: {}",
            fields.keys().cloned().collect::<Vec<_>>().join(", ")
        ));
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
        return Err(format!(
            "the field \"{field}\" of {type_id} is not one a cell can name an item by"
        ));
    }
    Ok(definition)
}

/// Reads the `fields` of a type, or says why it cannot.
pub(crate) type FieldsOf<'a> = dyn FnMut(&str) -> Result<Map<String, Value>, String> + 'a;

/// Checks each link against the registry and gives the import what it needs of each. `fields_of` reads the `fields` of a type, as `GET /types/{id}` answers.
pub fn resolve_links(
    specs: &[LinkSpec],
    from_type: &str,
    registry: &Registry,
    fields_of: &mut FieldsOf<'_>,
) -> Result<Vec<Link>, String> {
    if specs.is_empty() {
        return Ok(Vec::new());
    }
    let from = registry
        .lineage(from_type)
        .ok_or_else(|| format!("no type \"{from_type}\" is registered"))?;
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
                return Err(format!(
                    "an edge of type {edge_type} needs properties, which an import does not write"
                ));
            }
            let from_constraints = listed(kind, "from_type_constraints");
            if from.admitted_by(&from_constraints) == Some(false) {
                return Err(format!(
                    "edges of type {edge_type} start from {}, not from {from_type}",
                    from_constraints.join(", ")
                ));
            }
            let target = &spec.type_id;
            if registry.lineage(target).is_none() {
                return Err(format!("no type \"{target}\" is registered"));
            }
            let hidden = ["app.", "system."]
                .iter()
                .any(|root| target.starts_with(root));
            if hidden && !matches!(spec.by, Named::Field(_)) {
                return Err(format!(
                    "a lookup by title or by source id leaves out app and system items: match {target} on a field, as {target}/FIELD"
                ));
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
                return Err(format!(
                    "edges of type {edge_type} link to {}, not to {target}",
                    to_constraints.join(", ")
                ));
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
                        definition: matched_definition(target, field, &fields_of(target)?)?,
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

/// The type an item answers with, from `GET /items/{id}`.
pub fn item_type(answer: &Value) -> Result<String, String> {
    answer
        .get("item")
        .unwrap_or(answer)
        .get("type")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "the instance's answer for the item names no type".to_string())
}

/// The columns of a table of an item, from `GET /items/{id}` and the `GET /types/{id}` of its type.
pub fn table_columns(
    item: &Value,
    definition: &Value,
    table: &str,
) -> Result<Map<String, Value>, String> {
    let held = item.get("item").unwrap_or(item);
    let type_id = item_type(item)?;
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
    Err(if declared.is_empty() {
        format!(
            "the item is of type {type_id}, which declares no table, so it holds no table named \"{table}\""
        )
    } else {
        format!(
            "the item, of type {type_id}, holds no table named \"{table}\"; its tables are: {}",
            declared.join(", ")
        )
    })
}

/// The `fields` of a type, from `GET /types/{id}`.
pub fn type_fields(definition: &Value) -> Map<String, Value> {
    definition
        .get("fields")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(value: &str) -> (String, String, String, Named) {
        let spec = link_spec(value).unwrap();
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
            assert!(link_spec(wrong).is_err(), "{wrong}");
        }
    }
}
