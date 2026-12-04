use napi_derive::napi;

/// A field of an item type, or a property of an edge type.
#[napi(object)]
pub struct TypeField {
    pub name: String,
    /// The field's own type, such as `string` or `thumbnail`.
    #[napi(js_name = "type")]
    pub type_: String,
    pub required: bool,
    /// The name an app shows for the field: the nearest one its type's chain names, else one made from its name, such as `Due At` for `due_at`.
    pub label: String,
    pub description: Option<String>,
    /// The type that declares it: the type itself, or the nearest one it inherits the field from.
    pub declared_by: String,
    /// The definition whole, as the server answers it.
    #[napi(ts_type = "Record<string, unknown>")]
    pub definition: serde_json::Value,
}

/// Where a type came from: `unknown` where the copy cannot tell.
#[napi(string_enum = "snake_case")]
pub enum TypeOrigin {
    Platform,
    Registered,
    Plugin,
    Unknown,
}

/// The plugin that installed a type.
#[napi(object)]
pub struct TypePlugin {
    pub name: String,
    pub version: String,
}

/// An item type as the copy holds it, with the fields it inherits.
#[napi(object)]
pub struct ItemType {
    pub id: String,
    pub label: Option<String>,
    /// The name an app shows for more than one item of the type, such as `People`: the type's own, else one made from its label.
    pub plural: String,
    pub description: Option<String>,
    pub parent: Option<String>,
    pub version: i64,
    /// The `revision` the server last answered for the type, to send back as the `revision` of a `PUT` or `DELETE /types/{id}` (`types/revision-put-current`).
    /// It changes when the copy syncs a changed type. Absent where the catalog carries none, such as a type Marfa ships.
    pub revision: Option<String>,
    pub fields: Vec<TypeField>,
    /// Each table the type declares or inherits, by name.
    #[napi(ts_type = "Record<string, unknown>")]
    pub tables: serde_json::Value,
    pub title_field: Option<String>,
    pub body_field: Option<String>,
    /// False where an item's body does not name it, such as a highlight's passage (`types/item-name-fields`).
    pub name_from_body: bool,
    /// The Iconify icon ID, `<set>:<name>`, such as `lucide:book-open`.
    pub icon: Option<String>,
    pub link_field: Option<String>,
    pub roles: Vec<String>,
    /// The resolved feed expiry window in days. Absent when the type has no window.
    pub feed_days: Option<i64>,
    /// Where the type came from.
    pub origin: TypeOrigin,
    /// The plugin that installed the type, absent for any other origin.
    pub plugin: Option<TypePlugin>,
    /// Whether a person can create items of the type.
    /// `false` for a `system.*` or `app.*` type and for one connectors hold read only; it restricts no write and says nothing of what this credential may write.
    pub creatable: bool,
}

/// Which end of an edge has the file that writes it in a folder, or neither.
#[napi(string_enum = "snake_case")]
pub enum EdgeWrittenFrom {
    From,
    To,
    None,
}

/// An edge type as the copy holds it.
#[napi(object)]
pub struct EdgeType {
    pub id: String,
    /// The name shown on the source end.
    pub label: String,
    /// The name shown on the target end.
    pub reverse_label: String,
    pub description: Option<String>,
    pub cardinality: String,
    /// The name the edge goes by read from its to item.
    pub reverse_name: Option<String>,
    pub written_from: EdgeWrittenFrom,
    pub from_type_constraints: Vec<String>,
    pub to_type_constraints: Vec<String>,
    pub cascade_on_delete: String,
    pub properties: Vec<TypeField>,
    pub shipped: bool,
    /// Whether the server refuses an edge of this type that closes a cycle through other edges of the type.
    pub acyclic: bool,
    /// Whether the server refuses a source its own target constraints admit.
    pub flat: bool,
}

/// A server's two catalogs as it lists them now.
#[napi(object)]
pub struct ServerCatalog {
    /// By id.
    pub item_types: Vec<ItemType>,
    /// By id.
    pub edge_types: Vec<EdgeType>,
}

fn type_field(field: marfa_core::TypeField) -> TypeField {
    TypeField {
        name: field.name,
        type_: field.r#type,
        required: field.required,
        label: field.label,
        description: field.description,
        declared_by: field.declared_by,
        definition: field.definition,
    }
}

pub(crate) fn item_type(held: marfa_core::ItemType) -> ItemType {
    ItemType {
        id: held.id,
        label: held.label,
        plural: held.plural,
        description: held.description,
        parent: held.parent,
        version: held.version,
        revision: held.revision,
        fields: held.fields.into_iter().map(type_field).collect(),
        tables: serde_json::Value::Object(held.tables),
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

pub(crate) fn edge_type(held: marfa_core::EdgeType) -> EdgeType {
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
        properties: held.properties.into_iter().map(type_field).collect(),
        shipped: held.shipped,
        acyclic: held.acyclic,
        flat: held.flat,
    }
}
