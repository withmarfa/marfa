use crate::{EdgeType, EdgeWrittenFrom, ItemType, JsonObject, TypeField, TypeOrigin, TypePlugin};

impl From<marfa_core::TypeField> for TypeField {
    fn from(field: marfa_core::TypeField) -> Self {
        TypeField {
            name: field.name,
            field_type: field.r#type,
            required: field.required,
            label: field.label,
            description: field.description,
            declared_by: field.declared_by,
            definition: match field.definition {
                serde_json::Value::Object(map) => map.into(),
                _ => JsonObject::default(),
            },
        }
    }
}

impl From<marfa_core::ItemType> for ItemType {
    fn from(held: marfa_core::ItemType) -> Self {
        ItemType {
            id: held.id,
            label: held.label,
            plural: held.plural,
            description: held.description,
            parent: held.parent,
            version: held.version,
            revision: held.revision,
            fields: held.fields.into_iter().map(Into::into).collect(),
            tables: held.tables.into(),
            title_field: held.title_field,
            body_field: held.body_field,
            name_from_body: held.name_from_body,
            icon: held.icon,
            link_field: held.link_field,
            roles: held.roles,
            feed_days: held.feed_days,
            origin: match held.origin {
                marfa_core::TypeOrigin::Platform => TypeOrigin::Platform,
                marfa_core::TypeOrigin::Registered => TypeOrigin::Registered,
                marfa_core::TypeOrigin::Plugin => TypeOrigin::Plugin,
                marfa_core::TypeOrigin::Unknown => TypeOrigin::Unknown,
            },
            plugin: held.plugin.map(|plugin| TypePlugin {
                name: plugin.name,
                version: plugin.version,
            }),
            creatable: held.creatable,
        }
    }
}

impl From<marfa_core::EdgeType> for EdgeType {
    fn from(held: marfa_core::EdgeType) -> Self {
        EdgeType {
            id: held.id,
            label: held.label,
            reverse_label: held.reverse_label,
            description: held.description,
            cardinality: held.cardinality,
            reverse_name: held.reverse_name,
            written_from: match held.written_from {
                marfa_core::WrittenFrom::From => EdgeWrittenFrom::From,
                marfa_core::WrittenFrom::To => EdgeWrittenFrom::To,
                marfa_core::WrittenFrom::None => EdgeWrittenFrom::None,
            },
            from_type_constraints: held.from_type_constraints,
            to_type_constraints: held.to_type_constraints,
            cascade_on_delete: held.cascade_on_delete,
            properties: held.properties.into_iter().map(Into::into).collect(),
            shipped: held.shipped,
            acyclic: held.acyclic,
            flat: held.flat,
        }
    }
}
