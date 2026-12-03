//! How two declarations of one field compare: a child against what it inherits.

use serde_json::Value;

use super::registry::Ancestry;
use super::{Obj, Registry, as_obj, describe, number, required, text};
use crate::number::same_value;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Conflict {
    pub attribute: &'static str,
    pub expected: String,
    pub actual: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ShapeConflict {
    pub field: String,
    pub attribute: &'static str,
    pub owner: String,
    pub inherited: String,
    pub declared: String,
}

const SHAPE_ATTRIBUTES: [&str; 7] = [
    "type",
    "format",
    "items_type",
    "searchable",
    "max_length",
    "max_items",
    "enum_values",
];

fn same(one: Option<&Value>, other: Option<&Value>) -> bool {
    match (one, other) {
        (Some(one), Some(other)) => same_value(one, other),
        _ => one == other,
    }
}

fn entry_shapes(members: Option<&Value>) -> Option<Value> {
    let mut members = members?.clone();
    if let Value::Object(members) = &mut members {
        for member in members.values_mut() {
            if let Value::Object(member) = member {
                member.remove("label");
                member.remove("description");
            }
        }
    }
    Some(members)
}

fn describe_shape_conflict(child: &Obj, ancestor: &Obj) -> Option<Conflict> {
    for attribute in SHAPE_ATTRIBUTES {
        if !same(child.get(attribute), ancestor.get(attribute)) {
            return Some(Conflict {
                attribute,
                expected: format!("{attribute} {}", describe(ancestor.get(attribute))),
                actual: format!("{attribute} {}", describe(child.get(attribute))),
            });
        }
    }
    for bound in ["minimum", "maximum"] {
        let Some(inherited) = number(ancestor.get(bound)) else {
            continue;
        };
        let own = number(child.get(bound));
        let narrower = own.is_some_and(|own| {
            if bound == "minimum" {
                own >= inherited
            } else {
                own <= inherited
            }
        });
        if !narrower {
            return Some(Conflict {
                attribute: if bound == "minimum" {
                    "minimum"
                } else {
                    "maximum"
                },
                expected: format!(
                    "{bound} {} than {inherited}",
                    if bound == "minimum" {
                        "no lower"
                    } else {
                        "no higher"
                    }
                ),
                actual: format!("{bound} {}", describe(child.get(bound))),
            });
        }
    }
    if !same(
        entry_shapes(child.get("items_fields")).as_ref(),
        entry_shapes(ancestor.get("items_fields")).as_ref(),
    ) {
        return Some(Conflict {
            attribute: "items_fields",
            expected: format!("items_fields {}", describe(ancestor.get("items_fields"))),
            actual: format!("items_fields {}", describe(child.get("items_fields"))),
        });
    }
    if required(ancestor) && !required(child) {
        return Some(Conflict {
            attribute: "required",
            expected: "required true (inherited)".into(),
            actual: describe(child.get("required")),
        });
    }
    None
}

pub(super) fn inherited_shape_conflicts<'a>(
    own: impl IntoIterator<Item = (&'a str, &'a Obj)>,
    ancestry: &Ancestry,
) -> Vec<ShapeConflict> {
    own.into_iter()
        .filter_map(|(field, definition)| {
            let held = ancestry.get(field)?;
            let conflict = describe_shape_conflict(definition, &held.definition)?;
            Some(ShapeConflict {
                field: field.to_string(),
                attribute: conflict.attribute,
                owner: held.owner.clone(),
                inherited: conflict.expected,
                declared: conflict.actual,
            })
        })
        .collect()
}

pub fn stored_shape_conflicts(schema: &Obj, registry: &Registry) -> Vec<ShapeConflict> {
    let Some(parent) = text(schema, "parent") else {
        return Vec::new();
    };
    let own = as_obj(schema.get("fields"))
        .into_iter()
        .flatten()
        .filter_map(|(name, def)| Some((name.as_str(), def.as_object()?)));
    inherited_shape_conflicts(own, &registry.ancestry(parent))
}

pub fn stored_thumbnail_conflicts(schema: &Obj, registry: &Registry) -> Vec<ShapeConflict> {
    let Some(parent) = text(schema, "parent") else {
        return Vec::new();
    };
    let ancestry = registry.ancestry(parent);
    let Some((first, held)) = ancestry
        .iter()
        .find(|(_, held)| text(&held.definition, "type") == Some("thumbnail"))
    else {
        return Vec::new();
    };
    as_obj(schema.get("fields"))
        .into_iter()
        .flatten()
        .filter_map(|(name, def)| Some((name.as_str(), def.as_object()?)))
        .filter(|(name, definition)| {
            *name != first
                && ancestry.get(name).is_none()
                && (text(definition, "type") == Some("thumbnail")
                    || text(definition, "format") == Some("thumbnail"))
        })
        .map(|(name, _)| ShapeConflict {
            field: name.to_string(),
            attribute: "thumbnail",
            owner: held.owner.clone(),
            inherited: format!("the thumbnail \"{first}\""),
            declared: format!("a second thumbnail \"{name}\""),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conflicts(inherited: &str, declared: &str) -> bool {
        let field = |values: &str| -> Obj {
            let text = format!(r#"{{"type":"array","items_type":"enum","enum_values":{values}}}"#);
            serde_json::from_str(&text).unwrap()
        };
        describe_shape_conflict(&field(declared), &field(inherited)).is_some()
    }

    #[test]
    fn an_enum_value_that_is_a_number_is_compared_as_a_read_writes_it() {
        assert!(!conflicts("[5.0]", "[5]"));
        assert!(!conflicts(
            "[1.2345678901234567e18]",
            "[1234567890123456800]"
        ));
        assert!(conflicts("[5]", "[6]"));
    }

    #[test]
    fn enum_values_are_compared_one_by_one() {
        assert!(!conflicts(r#"["a","b"]"#, r#"["a","b"]"#));
        assert!(conflicts(r#"["a","b"]"#, r#"["a|b"]"#));
        assert!(conflicts(r#"["a|b"]"#, r#"["a","b"]"#));
    }
}
