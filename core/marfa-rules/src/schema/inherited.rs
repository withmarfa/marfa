//! What a written definition gives exactly as the type inherits it, which is not stored as the type's own.

use serde_json::{Value, json};

use super::field::normalize_field;
use super::type_def::required_names;
use super::{Obj, Registry, as_obj, kind, resolve, text, with_field_labels};
use crate::catalog::merge_field_definition;
use crate::number::{same_object, same_value};

const FIELDS: &[&str] = &["fields"];
const POLICIES: [&[&str]; 4] = [
    &["version_policy"],
    &["retention_policy"],
    &["merge_policy", "fields"],
    &["merge_policy"],
];

#[derive(Debug, Clone)]
struct Restated {
    section: &'static [&'static str],
    name: String,
    inherited: Value,
}

/// A judged definition, stored without what it gives exactly as the type inherits it.
#[derive(Debug, Clone)]
pub struct Written {
    pub schema: Obj,
    restated: Vec<Restated>,
}

impl Written {
    pub(super) fn whole(schema: Obj) -> Written {
        Written {
            schema,
            restated: Vec::new(),
        }
    }

    /// Keeps as the type's own each member that `declared` names, whatever `declared` gives it.
    pub fn keeping_declared(&self, declared: &Obj) -> Obj {
        self.keeping(declared, true)
    }

    /// Keeps as the type's own each member that `held` also gives exactly as the type inherits it.
    pub fn keeping_restated(&self, held: &Obj) -> Obj {
        self.keeping(held, false)
    }

    fn keeping(&self, by: &Obj, however_given: bool) -> Obj {
        let mut schema = self.schema.clone();
        for member in &self.restated {
            let Some(own) = section(by, member.section).and_then(|held| held.get(&member.name))
            else {
                continue;
            };
            let value = if member.is_given_by(own) {
                own.clone()
            } else if however_given {
                without_words(&member.inherited)
            } else {
                continue;
            };
            insert(&mut schema, member.section, &member.name, value);
        }
        schema
    }
}

impl Restated {
    fn is_given_by(&self, own: &Value) -> bool {
        if self.section == FIELDS {
            own.as_object()
                .is_some_and(|own| restates(&self.name, own, &self.inherited))
        } else {
            same_value(own, &self.inherited)
        }
    }
}

// A subtype that names an inherited status word again is refused, so a kept status field names none.
fn without_words(inherited: &Value) -> Value {
    let mut own = inherited.clone();
    if let Value::Object(own) = &mut own
        && kind(own) == Some("status")
    {
        own.remove("status_values");
    }
    own
}

fn section<'a>(definition: &'a Obj, path: &[&str]) -> Option<&'a Obj> {
    path.iter()
        .try_fold(definition, |at, name| as_obj(at.get(*name)))
}

fn insert(definition: &mut Obj, path: &[&str], name: &str, value: Value) {
    match path.split_first() {
        None => {
            definition.insert(name.into(), value);
        }
        Some((first, rest)) => {
            let held = definition.entry(*first).or_insert_with(|| json!({}));
            if let Value::Object(held) = held {
                insert(held, rest, name, value);
            }
        }
    }
}

fn remove(definition: &mut Obj, path: &[&str], name: &str) {
    match path.split_first() {
        None => {
            definition.remove(name);
        }
        Some((first, rest)) => {
            if let Some(Value::Object(held)) = definition.get_mut(*first) {
                remove(held, rest, name);
                if held.is_empty() {
                    definition.remove(*first);
                }
            }
        }
    }
}

/// `own` is a normalized field, and `inherited` the field as the types above resolve it.
fn restates(name: &str, own: &Obj, inherited: &Value) -> bool {
    let Some(above) = inherited.as_object() else {
        return false;
    };
    let mut own = own.clone();
    if kind(&own) == Some("status") {
        for key in ["label", "description", "status_values"] {
            if let Some(value) = above.get(key).filter(|_| !own.contains_key(key)) {
                own.insert(key.into(), value.clone());
            }
        }
    }
    let labelled = |field: Value| with_field_labels(&Obj::from_iter([(name.to_string(), field)]));
    let own = match kind(&own) {
        Some("status") => Value::Object(own),
        _ => merge_field_definition(Some(inherited), &Value::Object(own)),
    };
    same_object(&labelled(own), &labelled(inherited.clone()))
}

/// `obj` without what it gives exactly as its parent's chain gives it.
pub(super) fn without_inherited(obj: &Obj, registry: &Registry) -> Written {
    let inherited = text(obj, "parent")
        .filter(|parent| !parent.is_empty() && Some(*parent) != text(obj, "id"))
        .and_then(|parent| resolve(registry, parent, true).ok().flatten());
    let Some(inherited) = inherited else {
        return Written::whole(obj.clone());
    };
    let mut restated = Vec::new();
    let required = required_names(obj);
    let sent = as_obj(obj.get("fields"));
    for (name, above) in section(&inherited, FIELDS).into_iter().flatten() {
        let Some(above) = above.as_object().map(|above| normalize_field(above, None)) else {
            continue;
        };
        let requires = required.contains(name);
        let above_requires = super::required(&above);
        let above = Value::Object(above);
        let same = match sent.and_then(|fields| fields.get(name)) {
            Some(own) => own
                .as_object()
                .is_some_and(|own| restates(name, &normalize_field(own, Some(requires)), &above)),
            None => requires && above_requires,
        };
        if same {
            restated.push(Restated {
                section: FIELDS,
                name: name.clone(),
                inherited: above,
            });
        }
    }
    for path in POLICIES {
        for (name, own) in section(obj, path).into_iter().flatten() {
            let above = section(&inherited, path).and_then(|held| held.get(name));
            if let Some(above) = above.filter(|above| !above.is_object() && same_value(own, above))
            {
                restated.push(Restated {
                    section: path,
                    name: name.clone(),
                    inherited: above.clone(),
                });
            }
        }
    }
    let mut schema = obj.clone();
    for member in &restated {
        remove(&mut schema, member.section, &member.name);
    }
    schema.entry("fields").or_insert_with(|| json!({}));
    if let Some(Value::Array(names)) = schema.get_mut("required") {
        names.retain(|name| {
            !restated
                .iter()
                .any(|member| member.section == FIELDS && name.as_str() == Some(&member.name))
        });
    }
    Written { schema, restated }
}
