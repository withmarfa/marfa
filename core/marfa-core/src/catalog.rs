use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use rusqlite::Connection;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::error::CoreError;
use crate::model::{Item, Shown};
use crate::store;
use crate::store::Unreadable;
use marfa_rules::catalog::{
    Catalog, CatalogEntry, EdgeType, ItemType, Lineage, lineage_of, resolve_item_type,
};
use marfa_rules::conflict::MergePolicy;
use marfa_rules::display::ItemDisplay;
use marfa_rules::wire::{WireCatalog, WireEdgeType};

/// A server's two catalogs as it lists them now, each type resolved as the
/// copy's own reads resolve it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ServerCatalog {
    /// By id.
    pub item_types: Vec<ItemType>,
    /// By id.
    pub edge_types: Vec<EdgeType>,
}

/// Held in a store of its own, so the reads that answer for the copy's
/// catalog answer for this one, and the copy's is left as it was.
pub(crate) fn served(listed: &WireCatalog) -> Result<ServerCatalog, CoreError> {
    let conn = store::open_in_memory()?;
    store::replace_catalog(&conn, listed)?;
    Ok(ServerCatalog {
        item_types: item_types(&conn)?,
        edge_types: edge_types(&conn)?,
    })
}

fn refuse_unless_held(conn: &Connection) -> Result<(), CoreError> {
    if store::catalog_held(conn)? {
        Ok(())
    } else {
        Err(CoreError::NoCatalog)
    }
}

fn object(id: &str, json: &str) -> Result<Map<String, Value>, CoreError> {
    match serde_json::from_str(json)? {
        Value::Object(row) => Ok(row),
        _ => Err(CoreError::Store(format!(
            "the held type {id} is not an object"
        ))),
    }
}

fn type_not_found(id: &str) -> CoreError {
    CoreError::NotFound {
        server: None,
        code: "type_not_found".into(),
        message: format!("the catalog this copy holds has no type {id}"),
    }
}

fn held_types(conn: &Connection) -> Result<HashMap<String, Map<String, Value>>, CoreError> {
    refuse_unless_held(conn)?;
    store::type_rows(conn)?
        .into_iter()
        .map(|(id, json)| object(&id, &json).map(|row| (id, row)))
        .collect()
}

pub(crate) fn lineage(conn: &Connection, id: &str) -> Result<Option<Lineage>, CoreError> {
    // One snapshot, so a catalog replaced between two rows cannot splice two chains.
    store::catalog_scope(conn, |conn| {
        if !store::catalog_held(conn)? {
            return Ok(None);
        }
        Ok(lineage_of(&chain_types(conn, id)?, id))
    })
}

fn chain_types(
    conn: &Connection,
    id: &str,
) -> Result<HashMap<String, Map<String, Value>>, CoreError> {
    let mut chain = HashMap::new();
    let mut next = Some(id.to_string());
    while let Some(at) = next.filter(|at| !chain.contains_key(at)) {
        let Some(json) = store::type_row(conn, &at)? else {
            break;
        };
        let row = object(&at, &json)?;
        next = row
            .get("parent")
            .and_then(Value::as_str)
            .map(str::to_string);
        chain.insert(at, row);
    }
    Ok(chain)
}

/// The type's merge policy as the server resolves it, root to leaf. None where the store lacks the type or one above it.
pub(crate) fn merge_policy(conn: &Connection, id: &str) -> Result<Option<MergePolicy>, CoreError> {
    let mut chain = chain_types(conn, id)?;
    let mut declared = Vec::new();
    let mut next = Some(id.to_string());
    while let Some(at) = next {
        let Some(row) = chain.remove(&at) else {
            return Ok(None);
        };
        next = row
            .get("parent")
            .and_then(Value::as_str)
            .map(str::to_string);
        declared.extend(row.get("merge_policy").cloned());
    }
    Ok(Some(
        declared
            .iter()
            .rev()
            .fold(MergePolicy::default(), MergePolicy::laid_over_by),
    ))
}

fn resolved(
    id: &str,
    held: &HashMap<String, Map<String, Value>>,
    hints: &Catalog,
) -> Result<ItemType, CoreError> {
    resolve_item_type(id, held, hints)?.ok_or_else(|| type_not_found(id))
}

pub fn item_types(conn: &Connection) -> Result<Vec<ItemType>, CoreError> {
    store::catalog_scope(conn, |conn| {
        let held = held_types(conn)?;
        let hints = load(conn)?;
        let mut ids: Vec<&String> = held.keys().collect();
        ids.sort();
        ids.into_iter()
            .map(|id| resolved(id, &held, &hints))
            .collect()
    })
}

pub fn item_type(conn: &Connection, id: &str) -> Result<ItemType, CoreError> {
    store::catalog_scope(conn, |conn| resolved(id, &held_types(conn)?, &load(conn)?))
}

pub(crate) fn item_tables(
    conn: &Connection,
    type_id: &str,
    properties: &Map<String, Value>,
) -> Result<Map<String, Value>, CoreError> {
    store::catalog_scope(conn, |conn| {
        let registry = marfa_rules::schema::Registry::new(held_types(conn)?.into_values());
        marfa_rules::schema::item_tables(&registry, type_id, properties)
            .map_err(|_| type_not_found(type_id))
    })
}

pub(crate) fn declare_table(
    conn: &Connection,
    hosts: &[(String, Map<String, Value>)],
    table: &str,
) -> Result<Vec<bool>, CoreError> {
    store::catalog_scope(conn, |conn| {
        let held = match held_types(conn) {
            Ok(held) => held,
            Err(CoreError::NoCatalog) => return Ok(vec![false; hosts.len()]),
            Err(error) => return Err(error),
        };
        let registry = marfa_rules::schema::Registry::new(held.into_values());
        Ok(hosts
            .iter()
            .map(|(type_id, properties)| {
                marfa_rules::schema::item_tables(&registry, type_id, properties)
                    .is_ok_and(|tables| tables.contains_key(table))
            })
            .collect())
    })
}

fn edge_type_of(id: &str, json: &str) -> Result<EdgeType, CoreError> {
    let wire: WireEdgeType = serde_json::from_str(json)
        .map_err(|error| CoreError::Store(format!("the held edge type {id}: {error}")))?;
    Ok(EdgeType::from_wire(wire)?)
}

pub fn edge_types(conn: &Connection) -> Result<Vec<EdgeType>, CoreError> {
    store::catalog_scope(conn, |conn| {
        refuse_unless_held(conn)?;
        store::edge_type_rows(conn)?
            .iter()
            .map(|(id, json)| edge_type_of(id, json))
            .collect()
    })
}

pub fn edge_type(conn: &Connection, id: &str) -> Result<EdgeType, CoreError> {
    store::catalog_scope(conn, |conn| {
        refuse_unless_held(conn)?;
        match store::edge_type_rows(conn)?
            .into_iter()
            .find(|(held, _)| held == id)
        {
            Some((id, json)) => edge_type_of(&id, &json),
            None => Err(CoreError::NotFound {
                server: None,
                code: "edge_type_not_found".into(),
                message: format!("the catalog this copy holds has no edge type {id}"),
            }),
        }
    })
}

/// The entries of the last few type sets read, by the stamp each was read under.
static READ: Mutex<Vec<(String, Entries)>> = Mutex::new(Vec::new());

type Entries = Arc<HashMap<String, CatalogEntry>>;

const KEPT: usize = 8;

#[cfg(test)]
thread_local! {
    static UNCACHED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Until it is dropped, this thread reads every catalog from the rows, for a test that watches those reads.
#[cfg(test)]
pub(crate) fn uncached() -> impl Drop {
    struct Reads;
    impl Drop for Reads {
        fn drop(&mut self) {
            UNCACHED.set(false);
        }
    }
    UNCACHED.set(true);
    Reads
}

pub fn load(conn: &Connection) -> Result<Catalog, CoreError> {
    let limit = crate::store::request_limit(conn)?;
    #[cfg(test)]
    if UNCACHED.get() {
        return Ok(Catalog::new(read_entries(conn)?, limit));
    }
    let Some(stamp) = store::types_stamp(conn)? else {
        return Ok(Catalog::new(read_entries(conn)?, limit));
    };
    let kept = READ.lock().ok().and_then(|read| {
        read.iter()
            .find(|(held, _)| *held == stamp)
            .map(|(_, entries)| entries.clone())
    });
    if let Some(entries) = kept {
        return Ok(Catalog::shared(entries, limit));
    }
    let entries = Arc::new(read_entries(conn)?);
    // A commit between the two reads leaves the rows newer than the stamp, and a stamp never returns.
    if store::types_stamp(conn)?.as_deref() == Some(stamp.as_str())
        && let Ok(mut read) = READ.lock()
    {
        if read.len() == KEPT {
            read.remove(0);
        }
        read.push((stamp, entries.clone()));
    }
    Ok(Catalog::shared(entries, limit))
}

fn read_entries(conn: &Connection) -> Result<HashMap<String, CatalogEntry>, CoreError> {
    let mut statement = conn.prepare(
        "SELECT id, parent, title_field, thumbnail_field,
                json_extract(json, '$.display_hints.body_field'),
                json_extract(json, '$.fields'),
                json_extract(json, '$.display_hints.icon'),
                json_extract(json, '$.display_hints.name_from_body')
           FROM types",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, Option<String>>(5)?,
            row.get::<_, Option<String>>(6)?,
            row.get::<_, Option<bool>>(7)?,
        ))
    })?;
    let mut entries = HashMap::new();
    for row in rows {
        let (id, parent, title_field, thumbnail_field, body_field, fields, icon, name_from_body) =
            row?;
        let definitions: Map<String, Value> = fields
            .map(|fields| serde_json::from_str(&fields))
            .transpose()?
            .unwrap_or_default();
        entries.insert(
            id,
            CatalogEntry {
                parent,
                title_field,
                thumbnail_field,
                body_field,
                name_from_body,
                icon,
                fields: definitions.keys().cloned().collect(),
                definitions,
            },
        );
    }
    Ok(entries)
}

pub trait CatalogExt {
    /// The text an item holds under its type's title and body properties; a
    /// value that is not a string shows as none.
    fn shown(&self, item: &Item) -> Shown;

    fn shown_unreadable(&self, item: &Item, unreadable: &Unreadable) -> Shown;

    /// A part is named after its host where `types/item-name-part` or `types/item-name-binned-host` names it; a host with no name is `Untitled` (`types/item-name-empty`).
    fn display_held(
        &self,
        conn: &Connection,
        id: &str,
        type_id: &str,
        properties: &Map<String, Value>,
    ) -> Result<ItemDisplay, CoreError>;

    fn refuse_over_request_limit(&self, payload: &str) -> Result<(), CoreError>;
}

impl CatalogExt for Catalog {
    fn shown(&self, item: &Item) -> Shown {
        let text = |property: &str| {
            item.properties
                .get(property)
                .and_then(Value::as_str)
                .map(str::to_string)
        };
        Shown {
            title: text(self.title_property(&item.r#type)),
            body: text(self.body_property(&item.r#type)),
            unreadable_properties: None,
        }
    }

    fn shown_unreadable(&self, item: &Item, unreadable: &Unreadable) -> Shown {
        Shown {
            unreadable_properties: unreadable.why(&item.id),
            ..self.shown(item)
        }
    }

    fn display_held(
        &self,
        conn: &Connection,
        id: &str,
        type_id: &str,
        properties: &Map<String, Value>,
    ) -> Result<ItemDisplay, CoreError> {
        if marfa_rules::display::title_name(properties, self.title_field(type_id)).is_none()
            && let Some(host) = store::naming_host(conn, id)?
            && (!host.in_bin || self.display_name(type_id, properties).is_none())
        {
            let host_name = self
                .display_name(&host.r#type, &host.properties)
                .unwrap_or_else(|| "Untitled".into());
            return Ok(marfa_rules::display::part_display(
                properties,
                self.body_field(type_id),
                &host.label,
                &host_name,
            ));
        }
        Ok(self.display(type_id, properties))
    }

    fn refuse_over_request_limit(&self, payload: &str) -> Result<(), CoreError> {
        match crate::model::RequestLimit::over(payload.len(), self.request_limit()) {
            Some(over) => Err(CoreError::Validation {
                server: None,
                code: crate::model::OVER_REQUEST_LIMIT.into(),
                message: format!("{}{}", crate::model::OVER_REQUEST_LIMIT_WRITE, over.words()),
                details: None,
            }),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
pub(crate) fn edge_type_for_tests(
    id: &str,
    reverse_name: Option<&str>,
    written_from: marfa_rules::catalog::End,
    cardinality: &str,
) -> EdgeType {
    EdgeType {
        id: id.into(),
        label: id.into(),
        reverse_label: id.into(),
        description: None,
        cardinality: cardinality.into(),
        reverse_name: reverse_name.map(str::to_string),
        written_from: written_from.into(),
        from_type_constraints: vec!["*".into()],
        to_type_constraints: vec!["*".into()],
        cascade_on_delete: "orphan".into(),
        properties: Vec::new(),
        shipped: false,
        acyclic: false,
        flat: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use marfa_rules::catalog::WrittenFrom;
    use serde_json::json;

    fn held(types: serde_json::Value, edge_types: serde_json::Value) -> Connection {
        let conn = store::open_in_memory().unwrap();
        let catalog = marfa_rules::wire::WireCatalog {
            types: serde_json::from_value(types).unwrap(),
            edge_types: serde_json::from_value(edge_types).unwrap(),
        };
        store::replace_catalog(&conn, &catalog).unwrap();
        conn
    }

    #[test]
    fn a_type_is_read_with_its_fields_resolved_as_the_server_resolves_them() {
        let conn = held(
            serde_json::json!([
                { "id": "acme.base", "label": "Base",
                  "fields": { "name": { "type": "string", "required": true },
                              "note": { "type": "string" } },
                  "display_hints": { "title_field": "name", "body_field": "note", "icon": "lucide:box" } },
                { "id": "acme.mid", "parent": "acme.base",
                  "fields": { "name": { "type": "string", "required": true, "description": "again" } },
                  "display_hints": { "title_field": "name" } },
                { "id": "acme.leaf", "parent": "acme.mid", "label": "Leaf",
                  "fields": { "stars": { "type": "number" } } }
            ]),
            serde_json::json!([]),
        );
        let leaf = item_type(&conn, "acme.leaf").unwrap();
        let declared: Vec<(&str, &str)> = leaf
            .fields
            .iter()
            .map(|field| (field.name.as_str(), field.declared_by.as_str()))
            .collect();
        assert_eq!(
            declared,
            [
                ("name", "acme.mid"),
                ("note", "acme.base"),
                ("stars", "acme.leaf")
            ],
            "a field declared again nearer the type did not take the place of the one above it"
        );
        assert_eq!(leaf.fields[0].description.as_deref(), Some("again"));
        assert_eq!(
            (
                leaf.title_field.as_deref(),
                leaf.body_field.as_deref(),
                leaf.icon.as_deref()
            ),
            (Some("name"), Some("note"), Some("lucide:box")),
            "each hint comes from the nearest type that sets it"
        );
        assert_eq!(leaf.label.as_deref(), Some("Leaf"));
        assert_eq!(leaf.parent.as_deref(), Some("acme.mid"));
        assert_eq!(item_types(&conn).unwrap().len(), 3);
    }

    #[test]
    fn a_field_reads_with_the_nearest_label_its_chain_names_and_a_type_with_its_plural() {
        let entries = |label: Option<&str>| {
            let mut member = serde_json::json!({ "type": "string" });
            if let Some(label) = label {
                member["label"] = label.into();
            }
            serde_json::json!({ "type": "array", "items_type": "object",
                                "items_fields": { "phone_number": member } })
        };
        let conn = held(
            serde_json::json!([
                { "id": "acme.person", "label": "Person", "plural": "People",
                  "fields": { "score": { "type": "integer", "label": "Given" },
                              "due_at": { "type": "string" },
                              "contacts": entries(Some("Given Member")) } },
                { "id": "acme.author", "parent": "acme.person", "label": "Story",
                  "fields": { "score": { "type": "integer", "description": "again" },
                              "contacts": entries(None) } },
                { "id": "acme.editor", "parent": "acme.person",
                  "fields": { "score": { "type": "integer", "label": "Mine" },
                              "contacts": entries(Some("My Member")) } },
                { "id": "acme.bare", "fields": { "contacts": entries(None) } }
            ]),
            serde_json::json!([]),
        );
        let labels = |id: &str| -> Vec<(String, String, Option<String>)> {
            item_type(&conn, id)
                .unwrap()
                .fields
                .into_iter()
                .map(|field| {
                    let member = field.definition["items_fields"]["phone_number"]["label"]
                        .as_str()
                        .map(str::to_string);
                    let defined = field.definition["label"].as_str().unwrap().to_string();
                    assert_eq!(defined, field.label, "{id}.{}", field.name);
                    (field.name, field.label, member)
                })
                .collect()
        };
        let row = |name: &str, label: &str, member: Option<&str>| {
            (
                name.to_string(),
                label.to_string(),
                member.map(str::to_string),
            )
        };
        assert_eq!(
            labels("acme.author"),
            [
                row("score", "Given", None),
                row("due_at", "Due At", None),
                row("contacts", "Contacts", Some("Given Member")),
            ],
            "a declaration that names no label keeps the one above it"
        );
        assert_eq!(
            labels("acme.editor"),
            [
                row("score", "Mine", None),
                row("due_at", "Due At", None),
                row("contacts", "Contacts", Some("My Member")),
            ]
        );
        assert_eq!(
            labels("acme.person")[0],
            row("score", "Given", None),
            "a child's label reached its parent"
        );
        assert_eq!(
            labels("acme.bare"),
            [row("contacts", "Contacts", Some("Phone Number"))]
        );

        let plural = |id: &str| item_type(&conn, id).unwrap().plural;
        assert_eq!(plural("acme.person"), "People");
        assert_eq!(
            plural("acme.author"),
            "Stories",
            "a plural made from its own label, not its parent's"
        );
        assert_eq!(plural("acme.editor"), "Editors", "a type with no label");
    }

    #[test]
    fn a_status_field_declared_again_keeps_the_words_above_it_and_adds_its_own() {
        let words = |list: &[(&str, &str)]| {
            Value::Array(
                list.iter()
                    .map(|(value, group)| json!({ "value": value, "group": group }))
                    .collect(),
            )
        };
        let conn = held(
            json!([
                { "id": "acme.task",
                  "fields": { "status": { "type": "status", "description": "Where it stands",
                                          "status_values": words(&[("todo", "not_started"), ("done", "completed")]) } } },
                { "id": "acme.chore", "parent": "acme.task",
                  "fields": { "status": { "type": "status", "required": true,
                                          "status_values": words(&[("waiting", "in_progress"), ("todo", "canceled")]) } } },
                { "id": "acme.errand", "parent": "acme.chore",
                  "fields": { "status": { "type": "status" } } },
                { "id": "acme.list", "parent": "acme.task",
                  "fields": { "status": { "type": "string" } } }
            ]),
            json!([]),
        );
        let errand = item_type(&conn, "acme.errand").unwrap();
        let status = &errand.fields[0];
        assert_eq!(status.declared_by, "acme.errand");
        assert!(
            status.required,
            "a declaration that leaves required out dropped it"
        );
        assert_eq!(status.description.as_deref(), Some("Where it stands"));
        assert_eq!(
            status.definition["status_values"],
            words(&[
                ("todo", "not_started"),
                ("done", "completed"),
                ("waiting", "in_progress")
            ]),
            "the chain's words were not joined root first, each word once in the group it first took"
        );
        let list = item_type(&conn, "acme.list").unwrap();
        assert_eq!(
            list.fields[0].definition,
            json!({ "type": "string", "label": "Status" })
        );

        let catalog = load(&conn).unwrap();
        let fields = catalog.status_fields();
        let named: Vec<(&str, usize)> = fields
            .iter()
            .map(|field| (field.type_id.as_str(), field.words.len()))
            .collect();
        assert_eq!(
            named,
            [("acme.chore", 3), ("acme.errand", 3), ("acme.task", 2)]
        );
        let required = |type_id: &str| {
            catalog
                .validate_properties(type_id, &Map::new(), true)
                .is_err()
        };
        assert!(required("acme.errand") && !required("acme.task"));
    }

    #[test]
    fn every_reader_takes_each_hint_from_the_nearest_type_that_sets_it() {
        let conn = held(
            serde_json::json!([
                { "id": "acme.base", "fields": { "name": { "type": "string" } },
                  "display_hints": { "title_field": "name", "body_field": "text", "icon": "lucide:box" } },
                { "id": "acme.leaf", "parent": "acme.base",
                  "fields": { "comment": { "type": "string" } },
                  "display_hints": { "body_field": "comment" } },
                { "id": "acme.starred", "parent": "acme.base", "fields": {},
                  "display_hints": { "icon": "lucide:star" } },
                { "id": "acme.titled", "parent": "acme.starred",
                  "fields": { "label": { "type": "string" } },
                  "display_hints": { "title_field": "label" } },
                { "id": "acme.bare", "parent": "acme.base", "fields": {} }
            ]),
            serde_json::json!([]),
        );
        let catalog = load(&conn).unwrap();
        let hints = |id: &str| {
            (
                catalog.title_field(id).map(str::to_string),
                catalog.body_field(id).map(str::to_string),
                catalog.icon(id).map(str::to_string),
            )
        };
        let some = |value: &str| Some(value.to_string());
        assert_eq!(
            hints("acme.leaf"),
            (some("name"), some("comment"), some("lucide:box")),
            "a subtype naming only its body lost its parent's title or icon"
        );
        assert_eq!(
            hints("acme.starred"),
            (some("name"), some("text"), some("lucide:star")),
            "a subtype naming only an icon lost its parent's title or body"
        );
        assert_eq!(
            hints("acme.titled"),
            (some("label"), some("text"), some("lucide:star")),
            "a hint was not taken from the nearest type that sets it"
        );
        assert_eq!(
            hints("acme.bare"),
            (some("name"), some("text"), some("lucide:box"))
        );
        assert_eq!(hints("acme.unheld"), (None, None, None));
        let leaf = item_type(&conn, "acme.leaf").unwrap();
        assert_eq!(
            (
                leaf.title_field.as_deref(),
                leaf.body_field.as_deref(),
                leaf.icon.as_deref()
            ),
            (Some("name"), Some("comment"), Some("lucide:box"))
        );
    }

    #[test]
    fn an_item_shows_the_title_and_body_its_types_hints_name() {
        let conn = held(
            serde_json::json!([
                { "id": "acme.event", "fields": { "title": { "type": "string" },
                                                   "description": { "type": "string" } },
                  "display_hints": { "title_field": "title", "body_field": "description" } },
                { "id": "acme.event.session", "parent": "acme.event",
                  "fields": { "transcript": { "type": "string" } },
                  "display_hints": { "title_field": "title", "body_field": "transcript" } },
                { "id": "acme.event.call", "parent": "acme.event", "fields": {} },
                { "id": "acme.event.memo", "parent": "acme.event",
                  "fields": { "text": { "type": "string" } },
                  "display_hints": { "body_field": "text" } },
                { "id": "acme.person", "fields": { "name": { "type": "string" } },
                  "display_hints": { "title_field": "name" } },
                { "id": "acme.person.fan", "parent": "acme.person",
                  "fields": { "quote": { "type": "string" } },
                  "display_hints": { "body_field": "quote" } },
                { "id": "acme.plain", "fields": {} }
            ]),
            serde_json::json!([]),
        );
        let catalog = load(&conn).unwrap();
        let item = |r#type: &str, properties: serde_json::Value| Item {
            id: "i".into(),
            r#type: r#type.into(),
            properties: serde_json::from_value(properties).unwrap(),
            state: crate::model::ItemState::Active,
            tier: None,
            version: 1,
            schema_version: 0,
            source: "s".into(),
            source_id: None,
            occurred_at: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            last_activity_at: String::new(),
            capture_latitude: None,
            capture_longitude: None,
            trashed_at: None,
            restored_at: None,
            read_only: false,
            read_only_reason: None,
            tags: Vec::new(),
        };
        let shown = |r#type: &str, properties: serde_json::Value| {
            let shown = catalog.shown(&item(r#type, properties));
            (shown.title, shown.body)
        };
        let text = |value: &str| Some(value.to_string());
        let every = serde_json::json!({
            "title": "T", "body": "B", "description": "D", "transcript": "S",
            "text": "X", "name": "N"
        });
        assert_eq!(shown("acme.event", every.clone()), (text("T"), text("D")));
        assert_eq!(
            shown("acme.event.session", every.clone()),
            (text("T"), text("S")),
            "a subtype's own body field lost to its parent's"
        );
        assert_eq!(
            shown("acme.event.call", every.clone()),
            (text("T"), text("D")),
            "a subtype with no hints of its own did not take its parent's"
        );
        assert_eq!(
            shown("acme.event.memo", every.clone()),
            (text("T"), text("X")),
            "a subtype naming only its body did not fall back to `title`"
        );
        assert_eq!(shown("acme.person", every.clone()), (text("N"), text("B")));
        assert_eq!(
            shown(
                "acme.person.fan",
                serde_json::json!({ "name": "N", "quote": "Q", "title": "T" })
            ),
            (text("N"), text("Q")),
            "a subtype naming only its body lost its parent's title field"
        );
        assert_eq!(shown("acme.plain", every.clone()), (text("T"), text("B")));
        assert_eq!(
            shown("acme.unheld", every),
            (text("T"), text("B")),
            "a type the catalog does not hold took no fallback"
        );
        assert_eq!(
            shown(
                "acme.person",
                serde_json::json!({ "name": 3, "body": ["B"] })
            ),
            (None, None),
            "a value that is not text was shown as text"
        );
    }

    #[test]
    fn public_item_type_reads_keep_fields_and_hints_in_one_snapshot() {
        let _reads = uncached();
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        for single in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("core.sqlite");
            let writing = store::open(&path).unwrap();
            let catalog = |field: &str| marfa_rules::wire::WireCatalog {
                types: serde_json::from_value(serde_json::json!([{
                    "id": "acme.note", "fields": {field: {"type": "string"}},
                    "display_hints": {"title_field": field}
                }]))
                .unwrap(),
                edge_types: Vec::new(),
            };
            store::replace_catalog(&writing, &catalog("old")).unwrap();
            let reading = crate::Core::open_reader(&path).unwrap();
            let changed = Arc::new(AtomicBool::new(false));
            let witnessed = changed.clone();
            reading
                .conn()
                .unwrap()
                .authorizer(Some(move |ctx: AuthContext<'_>| {
                    if matches!(
                        ctx.action,
                        AuthAction::Read {
                            table_name: "types",
                            column_name: "parent"
                        }
                    ) && !witnessed.swap(true, Ordering::SeqCst)
                    {
                        store::replace_catalog(&writing, &catalog("new")).unwrap();
                    }
                    Authorization::Allow
                }))
                .unwrap();
            let old = if single {
                reading.item_type("acme.note").unwrap()
            } else {
                reading.item_types().unwrap().remove(0)
            };
            assert!(
                changed.load(Ordering::SeqCst),
                "the concurrent refresh did not run"
            );
            assert_eq!(old.fields[0].name, "old");
            assert_eq!(old.title_field.as_deref(), Some("old"));
            let new = reading.item_type("acme.note").unwrap();
            assert_eq!(new.fields[0].name, "new");
            assert_eq!(new.title_field.as_deref(), Some("new"));
        }
    }

    #[test]
    fn public_catalog_reads_nest_without_finishing_the_callers_transaction() {
        let core = crate::Core::open_in_memory(None).unwrap();
        let catalog = marfa_rules::wire::WireCatalog {
            types: serde_json::from_value(serde_json::json!([{ "id": "acme.note", "fields": {} }]))
                .unwrap(),
            edge_types: vec![
                serde_json::json!({ "id": "references", "label": "References", "reverse_label": "Referenced By", "cardinality": "many-to-many", "from_type_constraints": ["*"], "to_type_constraints": ["*"], "cascade_on_delete": "orphan", "property_schema": {}, "shipped": true, "written_from": "from" }),
            ],
        };
        {
            let conn = core.conn().unwrap();
            store::replace_catalog(&conn, &catalog).unwrap();
            conn.execute_batch("BEGIN; INSERT INTO meta(key, value) VALUES ('caller', 'kept')")
                .unwrap();
        }
        assert_eq!(core.item_types().unwrap()[0].id, "acme.note");
        assert_eq!(core.item_type("acme.note").unwrap().id, "acme.note");
        assert_eq!(core.edge_types().unwrap()[0].id, "references");
        assert_eq!(core.edge_type("references").unwrap().id, "references");
        assert!(matches!(
            core.item_type("missing"),
            Err(CoreError::NotFound { .. })
        ));
        assert!(matches!(
            core.edge_type("missing"),
            Err(CoreError::NotFound { .. })
        ));
        let conn = core.conn().unwrap();
        assert!(
            !conn.is_autocommit(),
            "a nested read ended its caller's transaction"
        );
        assert_eq!(
            store::meta_get(&conn, "caller").unwrap().as_deref(),
            Some("kept")
        );
        conn.execute_batch("ROLLBACK").unwrap();
        assert_eq!(store::meta_get(&conn, "caller").unwrap(), None);
        drop(conn);
        assert_eq!(core.item_types().unwrap()[0].id, "acme.note");
    }

    #[test]
    fn a_catalog_that_cannot_be_written_whole_writes_nothing() {
        let conn = store::open_in_memory().unwrap();
        let catalog = marfa_rules::wire::WireCatalog {
            types: serde_json::from_value(serde_json::json!([{ "id": "acme.base" }])).unwrap(),
            edge_types: vec![serde_json::json!({ "cardinality": "many-to-many" })],
        };
        assert!(store::replace_catalog(&conn, &catalog).is_err());
        assert_eq!(store::catalog_version(&conn).unwrap(), None);
        assert!(
            store::type_rows(&conn).unwrap().is_empty(),
            "the item types were written though the edge types were refused"
        );
    }

    #[test]
    fn a_failed_catalog_rollback_reports_both_errors_without_committing_partial_writes() {
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization, TransactionOperation};
        let mut conn = held(
            serde_json::json!([{ "id": "acme.old" }]),
            serde_json::json!([]),
        );
        conn.execute_batch("BEGIN; INSERT INTO meta(key, value) VALUES ('caller', 'kept')")
            .unwrap();
        conn.authorizer(Some(|ctx: AuthContext<'_>| {
            if matches!(
                ctx.action,
                AuthAction::Savepoint {
                    operation: TransactionOperation::Rollback,
                    ..
                }
            ) {
                Authorization::Deny
            } else {
                Authorization::Allow
            }
        }))
        .unwrap();
        let catalog = marfa_rules::wire::WireCatalog {
            types: serde_json::from_value(serde_json::json!([{ "id": "acme.partial" }])).unwrap(),
            edge_types: vec![serde_json::json!({ "cardinality": "many-to-many" })],
        };
        let error = store::replace_catalog(&conn, &catalog)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("id"),
            "the original catalog error was lost: {error}"
        );
        assert!(
            error.contains("rollback"),
            "the rollback failure was hidden: {error}"
        );
        assert!(
            !conn.is_autocommit(),
            "cleanup committed or discarded the caller's transaction"
        );
        assert_eq!(
            store::meta_get(&conn, "caller").unwrap().as_deref(),
            Some("kept")
        );
        assert_eq!(
            store::type_rows(&conn).unwrap()[0].0,
            "acme.partial",
            "the failing operation made no partial write to protect"
        );
        conn.authorizer(None::<fn(AuthContext<'_>) -> Authorization>)
            .unwrap();
        conn.execute_batch("ROLLBACK").unwrap();
        assert_eq!(store::type_rows(&conn).unwrap()[0].0, "acme.old");
        assert_eq!(store::meta_get(&conn, "caller").unwrap(), None);
        assert!(conn.is_autocommit());
    }

    #[test]
    fn a_failed_catalog_write_rolls_back_only_its_scope() {
        for fail_release in [false, true] {
            use rusqlite::hooks::{AuthAction, AuthContext, Authorization, TransactionOperation};
            let mut conn = held(
                serde_json::json!([{ "id": "acme.old" }]),
                serde_json::json!([]),
            );
            conn.execute_batch("BEGIN; INSERT INTO meta(key, value) VALUES ('caller', 'kept')")
                .unwrap();
            let opened = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
            let captured = opened.clone();
            let mut denied = false;
            conn.authorizer(Some(move |ctx: AuthContext<'_>| {
                if let AuthAction::Savepoint {
                    operation: TransactionOperation::Begin,
                    savepoint_name,
                } = ctx.action
                {
                    *captured.lock().unwrap() = savepoint_name.to_string();
                }
                if fail_release
                    && !denied
                    && matches!(
                        ctx.action,
                        AuthAction::Savepoint {
                            operation: TransactionOperation::Release,
                            ..
                        }
                    )
                {
                    denied = true;
                    Authorization::Deny
                } else {
                    Authorization::Allow
                }
            }))
            .unwrap();
            let catalog = marfa_rules::wire::WireCatalog {
                types: serde_json::from_value(serde_json::json!([{ "id": "acme.new" }])).unwrap(),
                edge_types: if fail_release {
                    Vec::new()
                } else {
                    vec![serde_json::json!({ "cardinality": "many-to-many" })]
                },
            };
            assert!(store::replace_catalog(&conn, &catalog).is_err());
            assert!(!conn.is_autocommit());
            assert_eq!(store::type_rows(&conn).unwrap()[0].0, "acme.old");
            assert_eq!(store::catalog_version(&conn).unwrap(), Some(1));
            assert_eq!(
                store::meta_get(&conn, "caller").unwrap().as_deref(),
                Some("kept")
            );
            assert!(
                conn.execute_batch(&format!("RELEASE {}", opened.lock().unwrap()))
                    .is_err(),
                "cleanup left the catalog savepoint open"
            );
            conn.execute_batch("COMMIT").unwrap();
            assert_eq!(
                store::meta_get(&conn, "caller").unwrap().as_deref(),
                Some("kept")
            );
            assert_eq!(store::type_rows(&conn).unwrap()[0].0, "acme.old");
        }
    }

    #[test]
    fn a_transient_catalog_rollback_error_is_reported_and_cleanup_is_retried() {
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization, TransactionOperation};
        let mut conn = held(
            serde_json::json!([{ "id": "acme.old" }]),
            serde_json::json!([]),
        );
        let mut denied = false;
        conn.authorizer(Some(move |ctx: AuthContext<'_>| {
            if !denied
                && matches!(
                    ctx.action,
                    AuthAction::Savepoint {
                        operation: TransactionOperation::Rollback,
                        ..
                    }
                )
            {
                denied = true;
                Authorization::Deny
            } else {
                Authorization::Allow
            }
        }))
        .unwrap();
        let catalog = marfa_rules::wire::WireCatalog {
            types: serde_json::from_value(serde_json::json!([{ "id": "acme.partial" }])).unwrap(),
            edge_types: vec![serde_json::json!({ "cardinality": "many-to-many" })],
        };
        let error = store::replace_catalog(&conn, &catalog)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("id") && error.contains("rollback"),
            "{error}"
        );
        assert!(conn.is_autocommit(), "the retry left a savepoint open");
        assert_eq!(store::type_rows(&conn).unwrap()[0].0, "acme.old");
        assert_eq!(store::catalog_version(&conn).unwrap(), Some(1));
    }

    #[test]
    fn an_automatic_catalog_rollback_reports_the_original_failure() {
        let conn = held(
            serde_json::json!([{ "id": "acme.old" }]),
            serde_json::json!([]),
        );
        conn.execute_batch("CREATE TEMP TRIGGER abort_catalog BEFORE INSERT ON edge_types BEGIN SELECT RAISE(ROLLBACK, 'catalog aborted'); END;").unwrap();
        let catalog = marfa_rules::wire::WireCatalog {
            types: serde_json::from_value(serde_json::json!([{ "id": "acme.partial" }])).unwrap(),
            edge_types: vec![serde_json::json!({ "id": "references" })],
        };
        let error = store::replace_catalog(&conn, &catalog)
            .unwrap_err()
            .to_string();
        assert!(error.contains("catalog aborted"), "{error}");
        assert!(!error.contains("no such savepoint"), "{error}");
        assert!(conn.is_autocommit());
        assert_eq!(store::type_rows(&conn).unwrap()[0].0, "acme.old");
        assert_eq!(store::catalog_version(&conn).unwrap(), Some(1));
    }

    #[test]
    fn an_outer_catalog_scope_cleans_up_its_failed_nested_scope() {
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization, TransactionOperation};
        let mut conn = held(
            serde_json::json!([{ "id": "acme.old" }]),
            serde_json::json!([]),
        );
        let mut refused = 0;
        conn.authorizer(Some(move |ctx: AuthContext<'_>| {
            if matches!(
                ctx.action,
                AuthAction::Savepoint {
                    operation: TransactionOperation::Rollback,
                    ..
                }
            ) && refused < 2
            {
                refused += 1;
                Authorization::Deny
            } else {
                Authorization::Allow
            }
        }))
        .unwrap();
        let result = store::catalog_scope(&conn, |conn| {
            store::meta_set(conn, "outer_scope", "uncommitted")?;
            store::replace_catalog(
                conn,
                &marfa_rules::wire::WireCatalog {
                    types: serde_json::from_value(serde_json::json!([{ "id": "acme.partial" }]))
                        .unwrap(),
                    edge_types: vec![serde_json::json!({ "cardinality": "many-to-many" })],
                },
            )
        });
        assert!(result.is_err());
        assert!(
            conn.is_autocommit(),
            "cleanup released the failed inner scope instead of its own"
        );
        assert_eq!(store::meta_get(&conn, "outer_scope").unwrap(), None);
        assert_eq!(store::type_rows(&conn).unwrap()[0].0, "acme.old");
    }

    #[test]
    fn a_type_reads_the_feed_window_its_nearest_naming_type_gives() {
        let conn = held(
            serde_json::json!([
                { "id": "acme.base", "fields": {}, "retention_policy": { "feed_days": 30 } },
                { "id": "acme.silent", "parent": "acme.base", "fields": {} },
                { "id": "acme.empty", "parent": "acme.base", "fields": {}, "retention_policy": {} },
                { "id": "acme.keeps", "parent": "acme.base", "fields": {},
                  "retention_policy": { "feed_days": null } },
                { "id": "acme.keeps-below", "parent": "acme.keeps", "fields": {} },
                { "id": "acme.shorter", "parent": "acme.keeps", "fields": {},
                  "retention_policy": { "feed_days": 7 } },
                { "id": "acme.none", "fields": {} },
                { "id": "acme.orphan", "parent": "acme.unheld", "fields": {} },
                { "id": "acme.decimal", "fields": {}, "retention_policy": { "feed_days": 30.0 } },
                { "id": "acme.decimal-below", "parent": "acme.decimal", "fields": {} }
            ]),
            serde_json::json!([]),
        );
        let window = |id: &str| item_type(&conn, id).unwrap().feed_days;
        assert_eq!(window("acme.base"), Some(30));
        assert_eq!(
            window("acme.silent"),
            Some(30),
            "a type naming nothing lost its parent's window"
        );
        assert_eq!(
            window("acme.empty"),
            Some(30),
            "an empty policy hid its parent's window"
        );
        assert_eq!(
            window("acme.keeps"),
            None,
            "a child naming null took its parent's number"
        );
        assert_eq!(
            window("acme.keeps-below"),
            None,
            "a null was passed over for the number above it"
        );
        assert_eq!(window("acme.shorter"), Some(7));
        assert_eq!(window("acme.none"), None);
        assert_eq!(
            window("acme.orphan"),
            None,
            "a parent the copy lacks was an error"
        );
        assert_eq!(
            window("acme.decimal"),
            Some(30),
            "a whole number written as 30.0 read as no window"
        );
        assert_eq!(window("acme.decimal-below"), Some(30));
    }

    #[test]
    fn a_type_reads_the_origin_and_plugin_the_listing_gives_it() {
        use marfa_rules::catalog::TypeOrigin;
        let conn = held(
            serde_json::json!([
                { "id": "core.thing", "fields": {},
                  "provenance": { "origin": "platform", "plugin": null, "created_by": null } },
                { "id": "acme.own", "fields": {},
                  "provenance": { "origin": "registered", "plugin": null,
                                  "created_by": { "kind": "key", "id": "k" } } },
                { "id": "acme.plugged", "parent": "acme.own", "fields": {},
                  "provenance": { "origin": "plugin",
                                  "plugin": { "name": "tickets", "version": "1.2.0" } } },
                { "id": "acme.unrecorded", "fields": {},
                  "provenance": { "origin": "unknown", "plugin": null } },
                { "id": "acme.future", "fields": {},
                  "provenance": { "origin": "from-the-future", "plugin": null } },
                { "id": "acme.bare", "fields": {} },
                { "id": "acme.nameless", "fields": {},
                  "provenance": { "origin": "plugin", "plugin": null } },
                { "id": "acme.misplaced", "fields": {},
                  "provenance": { "origin": "registered",
                                  "plugin": { "name": "x", "version": "1" } } }
            ]),
            serde_json::json!([]),
        );
        let read = |id: &str| {
            let held = item_type(&conn, id).unwrap();
            (held.origin, held.plugin.map(|p| (p.name, p.version)))
        };
        assert_eq!(read("core.thing"), (TypeOrigin::Platform, None));
        assert_eq!(read("acme.own"), (TypeOrigin::Registered, None));
        assert_eq!(
            read("acme.plugged"),
            (TypeOrigin::Plugin, Some(("tickets".into(), "1.2.0".into()))),
            "a child took its parent's provenance, or lost its own"
        );
        assert_eq!(read("acme.unrecorded"), (TypeOrigin::Unknown, None));
        assert_eq!(
            read("acme.future"),
            (TypeOrigin::Unknown, None),
            "an origin the copy does not know was an error or a guess"
        );
        assert_eq!(read("acme.bare"), (TypeOrigin::Unknown, None));
        assert_eq!(
            read("acme.nameless"),
            (TypeOrigin::Unknown, None),
            "a plugin origin naming no plugin was believed"
        );
        assert_eq!(
            read("acme.misplaced"),
            (TypeOrigin::Registered, None),
            "a plugin on a type that is not a plugin's was kept"
        );
    }

    #[test]
    fn the_version_moves_when_only_a_types_plugin_changes_and_not_for_its_creator() {
        let conn = store::open_in_memory().unwrap();
        let catalog = |provenance: serde_json::Value| marfa_rules::wire::WireCatalog {
            types: serde_json::from_value(serde_json::json!([
                { "id": "acme.base", "fields": {}, "provenance": provenance }
            ]))
            .unwrap(),
            edge_types: Vec::new(),
        };
        let plugin = |version: &str, creator: serde_json::Value| {
            json!({ "origin": "plugin", "plugin": { "name": "tickets", "version": version },
                    "created_by": creator })
        };
        store::replace_catalog(&conn, &catalog(plugin("1.0.0", json!(null)))).unwrap();
        let first = store::catalog_version(&conn).unwrap();
        store::replace_catalog(
            &conn,
            &catalog(plugin("1.0.0", json!({ "kind": "key", "id": "a" }))),
        )
        .unwrap();
        assert_eq!(
            store::catalog_version(&conn).unwrap(),
            first,
            "a creator the copy does not answer moved the version"
        );
        store::replace_catalog(&conn, &catalog(plugin("1.1.0", json!(null)))).unwrap();
        assert_ne!(store::catalog_version(&conn).unwrap(), first);
        let second = store::catalog_version(&conn).unwrap();
        store::replace_catalog(
            &conn,
            &catalog(json!({ "origin": "registered", "plugin": null, "created_by": null })),
        )
        .unwrap();
        assert_ne!(store::catalog_version(&conn).unwrap(), second);
    }

    #[test]
    fn a_type_reads_the_revision_the_server_last_answered_and_it_moves_with_a_changed_type() {
        use store::CatalogChange;
        let conn = store::open_in_memory().unwrap();
        let catalog = |revision: serde_json::Value, label: &str| marfa_rules::wire::WireCatalog {
            types: serde_json::from_value(serde_json::json!([
                { "id": "acme.base", "label": label, "fields": {}, "revision": revision },
                { "id": "acme.child", "parent": "acme.base", "fields": {},
                  "revision": "child-1" },
                { "id": "acme.bare", "fields": {} }
            ]))
            .unwrap(),
            edge_types: Vec::new(),
        };
        let read = |id: &str| item_type(&conn, id).unwrap().revision;
        let shipped = store::open_in_memory().unwrap();
        store::hold_local_catalog(&shipped).unwrap();
        assert_eq!(
            item_type(&shipped, "core.note").unwrap().revision,
            None,
            "a shipped type was given one"
        );

        store::replace_catalog(&conn, &catalog(json!("r1"), "Base")).unwrap();
        assert_eq!(read("acme.base").as_deref(), Some("r1"));
        assert_eq!(
            read("acme.child").as_deref(),
            Some("child-1"),
            "a child took its parent's revision, or lost its own"
        );
        assert_eq!(
            read("acme.bare"),
            None,
            "a catalog naming none was given one"
        );

        let version = store::catalog_version(&conn).unwrap();
        assert_eq!(
            store::replace_catalog(&conn, &catalog(json!("r1"), "Base")).unwrap(),
            CatalogChange::Unchanged
        );
        assert_eq!(store::catalog_version(&conn).unwrap(), version);

        let change = store::replace_catalog(&conn, &catalog(json!("r2"), "Base")).unwrap();
        assert_eq!(read("acme.base").as_deref(), Some("r2"));
        assert_eq!(
            change,
            CatalogChange::UnindexedOnly,
            "a revision alone reindexed the copy's rows"
        );
        assert_ne!(store::catalog_version(&conn).unwrap(), version);

        let change = store::replace_catalog(&conn, &catalog(json!("r3"), "Renamed")).unwrap();
        assert_eq!(change, CatalogChange::Changed);
        assert_eq!(read("acme.base").as_deref(), Some("r3"));
    }

    #[test]
    fn a_held_row_still_carrying_its_creator_is_the_catalog_the_server_sends_again() {
        let conn = store::open_in_memory().unwrap();
        let catalog: marfa_rules::wire::WireCatalog = marfa_rules::wire::WireCatalog {
            types: serde_json::from_value(serde_json::json!([
                { "id": "acme.base", "fields": {},
                  "provenance": { "origin": "registered", "plugin": null,
                                  "created_by": { "kind": "key", "id": "a" } } }
            ]))
            .unwrap(),
            edge_types: Vec::new(),
        };
        store::replace_catalog(&conn, &catalog).unwrap();
        conn.execute(
            "UPDATE types SET json = json_set(json, '$.provenance.created_by',
                 json('{\"kind\":\"key\",\"id\":\"a\"}'))",
            [],
        )
        .unwrap();
        let held = store::catalog_version(&conn).unwrap();
        assert_eq!(
            store::replace_catalog(&conn, &catalog).unwrap(),
            store::CatalogChange::Unchanged,
            "a creator the copy never answers made the same catalog a change"
        );
        assert_eq!(store::catalog_version(&conn).unwrap(), held);
    }

    #[test]
    fn a_held_creator_in_any_position_leaves_the_same_catalog_unchanged() {
        let catalog: marfa_rules::wire::WireCatalog = marfa_rules::wire::WireCatalog {
            types: serde_json::from_value(serde_json::json!([
                { "id": "acme.base", "fields": {},
                  "provenance": { "origin": "plugin",
                                  "plugin": { "name": "tickets", "version": "1.0.0" },
                                  "created_by": null } }
            ]))
            .unwrap(),
            edge_types: Vec::new(),
        };
        let held_as = [
            r#"{"created_by":null,"origin":"plugin","plugin":{"name":"tickets","version":"1.0.0"}}"#,
            r#"{"origin":"plugin","created_by":null,"plugin":{"name":"tickets","version":"1.0.0"}}"#,
            r#"{"origin":"plugin","plugin":{"name":"tickets","version":"1.0.0"},"created_by":null}"#,
        ];
        for held_as in held_as {
            let conn = store::open_in_memory().unwrap();
            store::replace_catalog(&conn, &catalog).unwrap();
            conn.execute(
                "UPDATE types SET json = json_set(json, '$.provenance', json(?1))",
                [held_as],
            )
            .unwrap();
            let held = store::catalog_version(&conn).unwrap();
            assert_eq!(
                store::replace_catalog(&conn, &catalog).unwrap(),
                store::CatalogChange::Unchanged,
                "a creator held as {held_as} made the same catalog a change"
            );
            assert_eq!(store::catalog_version(&conn).unwrap(), held);
        }
    }

    #[test]
    fn a_type_whose_parents_loop_is_refused_rather_than_resolved() {
        let conn = held(
            serde_json::json!([
                { "id": "acme.a", "parent": "acme.b", "fields": {} },
                { "id": "acme.b", "parent": "acme.a", "fields": {} }
            ]),
            serde_json::json!([]),
        );
        assert!(matches!(
            item_type(&conn, "acme.a"),
            Err(CoreError::Decoding(_))
        ));
    }

    #[test]
    fn a_copy_with_no_catalog_refuses_rather_than_answering_none() {
        let conn = store::open_in_memory().unwrap();
        assert_eq!(item_types(&conn), Err(CoreError::NoCatalog));
        assert_eq!(edge_types(&conn), Err(CoreError::NoCatalog));
        assert_eq!(store::catalog_version(&conn).unwrap(), None);
        // The witness: an instance with no edge types is a catalog, and answers.
        let conn = held(serde_json::json!([]), serde_json::json!([]));
        assert_eq!(edge_types(&conn), Ok(Vec::new()));
        assert!(matches!(
            item_type(&conn, "acme.absent"),
            Err(CoreError::NotFound { code, .. }) if code == "type_not_found"
        ));
    }

    #[test]
    fn the_version_moves_when_either_catalog_changes_and_only_then() {
        let conn = store::open_in_memory().unwrap();
        let catalog = |reverse: &str| marfa_rules::wire::WireCatalog {
            types: Vec::new(),
            edge_types: vec![serde_json::json!({
                "id": "mentor-of", "label": "Mentees", "reverse_label": "Mentors",
                "cardinality": "one-to-many",
                "from_type_constraints": ["*"], "to_type_constraints": ["*"],
                "cascade_on_delete": "orphan", "property_schema": {},
                "reverse_name": reverse, "written_from": "to", "shipped": false
            })],
        };
        assert!(
            store::replace_catalog(&conn, &catalog("mentored-by"))
                .unwrap()
                .is_changed()
        );
        assert_eq!(store::catalog_version(&conn).unwrap(), Some(1));
        assert!(
            !store::replace_catalog(&conn, &catalog("mentored-by"))
                .unwrap()
                .is_changed()
        );
        assert_eq!(store::catalog_version(&conn).unwrap(), Some(1));
        assert!(
            store::replace_catalog(&conn, &catalog("taught-by"))
                .unwrap()
                .is_changed()
        );
        assert_eq!(store::catalog_version(&conn).unwrap(), Some(2));
        let mentor = edge_type(&conn, "mentor-of").unwrap();
        assert_eq!(
            (mentor.reverse_name.as_deref(), mentor.written_from),
            (Some("taught-by"), WrittenFrom::To)
        );
        assert_eq!(
            (mentor.label.as_str(), mentor.reverse_label.as_str()),
            ("Mentees", "Mentors")
        );
    }

    #[test]
    fn the_version_moves_when_only_a_types_feed_window_changes() {
        let conn = store::open_in_memory().unwrap();
        let catalog = |retention: serde_json::Value| marfa_rules::wire::WireCatalog {
            types: serde_json::from_value(serde_json::json!([
                { "id": "acme.base", "fields": {}, "retention_policy": retention }
            ]))
            .unwrap(),
            edge_types: Vec::new(),
        };
        store::replace_catalog(&conn, &catalog(json!({ "feed_days": 30 }))).unwrap();
        let first = store::catalog_version(&conn).unwrap();
        store::replace_catalog(&conn, &catalog(json!({ "feed_days": 30 }))).unwrap();
        assert_eq!(store::catalog_version(&conn).unwrap(), first);
        store::replace_catalog(&conn, &catalog(json!({ "feed_days": 7 }))).unwrap();
        assert_ne!(store::catalog_version(&conn).unwrap(), first);
        assert_eq!(item_type(&conn, "acme.base").unwrap().feed_days, Some(7));
        let second = store::catalog_version(&conn).unwrap();
        store::replace_catalog(&conn, &catalog(json!({ "feed_days": null }))).unwrap();
        assert_ne!(store::catalog_version(&conn).unwrap(), second);
        assert_eq!(item_type(&conn, "acme.base").unwrap().feed_days, None);
    }

    #[test]
    fn a_held_edge_type_without_its_labels_reads_with_the_ones_the_server_makes() {
        let conn = store::open_in_memory().unwrap();
        let catalog = marfa_rules::wire::WireCatalog {
            types: Vec::new(),
            edge_types: vec![
                serde_json::json!({
                    "id": "acme.mentor-of", "cardinality": "one-to-many",
                    "from_type_constraints": ["*"], "to_type_constraints": ["*"],
                    "cascade_on_delete": "orphan", "property_schema": {},
                    "written_from": "from", "shipped": false
                }),
                serde_json::json!({
                    "id": "acme.reviews", "label": "Reviews", "cardinality": "one-to-many",
                    "from_type_constraints": ["*"], "to_type_constraints": ["*"],
                    "cascade_on_delete": "orphan", "property_schema": {},
                    "written_from": "from", "shipped": false
                }),
            ],
        };
        store::replace_catalog(&conn, &catalog).unwrap();
        let held = edge_type(&conn, "acme.mentor-of").unwrap();
        assert_eq!(
            (held.label.as_str(), held.reverse_label.as_str()),
            ("Mentor Of", "Mentor Of")
        );
        let labelled = edge_type(&conn, "acme.reviews").unwrap();
        assert_eq!(
            (labelled.label.as_str(), labelled.reverse_label.as_str()),
            ("Reviews", "Reviews")
        );
    }

    fn type_reads_during(conn: &mut Connection, run: impl FnOnce(&Connection)) -> usize {
        use rusqlite::trace::{TraceEvent, TraceEventCodes};
        use std::sync::atomic::{AtomicUsize, Ordering};
        static READS: AtomicUsize = AtomicUsize::new(0);
        READS.store(0, Ordering::SeqCst);
        conn.trace_v2(
            TraceEventCodes::SQLITE_TRACE_STMT,
            Some(|event: TraceEvent<'_>| {
                if let TraceEvent::Stmt(_, sql) = event
                    && sql.contains("FROM types")
                {
                    READS.fetch_add(1, Ordering::SeqCst);
                }
            }),
        )
        .unwrap();
        run(conn);
        conn.trace_v2(TraceEventCodes::empty(), None::<fn(TraceEvent<'_>)>)
            .unwrap();
        READS.load(Ordering::SeqCst)
    }

    fn types_of(ids: &[&str]) -> Vec<marfa_rules::wire::WireType> {
        ids.iter()
            .map(|id| store::testing::wire_type(id, None, None))
            .collect()
    }

    #[test]
    fn a_catalog_is_read_from_the_rows_once_for_as_long_as_the_types_are_unchanged() {
        let mut conn = store::open_in_memory().unwrap();
        store::replace_types(&conn, &types_of(&["acme.a", "acme.b"])).unwrap();
        let first = load(&conn).unwrap();
        let reads = type_reads_during(&mut conn, |conn| {
            for _ in 0..5 {
                let again = load(conn).unwrap();
                assert!(Arc::ptr_eq(first.entries(), again.entries()));
            }
        });
        assert_eq!(reads, 0, "the rows were read again with no change to them");

        store::note_request_limit(&conn, Some(1234)).unwrap();
        let limited = load(&conn).unwrap();
        assert_eq!(limited.request_limit(), Some(1234));
        assert!(Arc::ptr_eq(first.entries(), limited.entries()));

        store::replace_types(&conn, &types_of(&["acme.a", "acme.b"])).unwrap();
        assert!(Arc::ptr_eq(first.entries(), load(&conn).unwrap().entries()));
    }

    #[test]
    fn a_catalog_follows_each_change_to_the_types_and_each_rollback_of_one() {
        let mut conn = store::open_in_memory().unwrap();
        store::replace_types(&conn, &types_of(&["acme.a"])).unwrap();
        let before = load(&conn).unwrap();
        assert!(before.known("acme.a") && !before.known("acme.b"));

        let tx = conn.transaction().unwrap();
        store::replace_types(&tx, &types_of(&["acme.b"])).unwrap();
        let inside = load(&tx).unwrap();
        assert!(inside.known("acme.b") && !inside.known("acme.a"));
        tx.rollback().unwrap();
        let after = load(&conn).unwrap();
        assert!(after.known("acme.a") && !after.known("acme.b"));
        assert!(Arc::ptr_eq(before.entries(), after.entries()));

        store::replace_types(&conn, &types_of(&["acme.c"])).unwrap();
        let changed = load(&conn).unwrap();
        assert!(changed.known("acme.c") && !changed.known("acme.a"));
    }

    #[test]
    fn two_stores_with_different_types_never_share_a_catalog() {
        let one = store::open_in_memory().unwrap();
        let two = store::open_in_memory().unwrap();
        store::replace_types(&one, &types_of(&["acme.one"])).unwrap();
        store::replace_types(&two, &types_of(&["acme.two"])).unwrap();
        for _ in 0..2 {
            assert!(load(&one).unwrap().known("acme.one"));
            assert!(load(&two).unwrap().known("acme.two"));
            assert!(!load(&two).unwrap().known("acme.one"));
        }
    }

    #[test]
    fn a_store_with_no_types_has_no_stamp_and_the_first_types_written_give_it_one() {
        let mut conn = store::open_in_memory().unwrap();
        assert!(store::types_stamp(&conn).unwrap().is_none());
        let empty = type_reads_during(&mut conn, |conn| {
            assert!(!load(conn).unwrap().known("acme.a"));
            load(conn).unwrap();
        });
        assert_eq!(empty, 2, "a store with no stamp is read at every load");

        conn.execute("INSERT INTO types (id, json) VALUES ('acme.a', '{}')", [])
            .unwrap();
        assert!(store::types_stamp(&conn).unwrap().is_some());
        let stamped = type_reads_during(&mut conn, |conn| {
            assert!(load(conn).unwrap().known("acme.a"));
            load(conn).unwrap();
        });
        assert_eq!(stamped, 1, "only the first load reads the rows");
    }

    #[test]
    fn a_catalog_follows_a_write_to_the_types_that_goes_through_no_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite");
        let writing = store::open(&path).unwrap();
        let reading = store::open(&path).unwrap();
        store::replace_types(&writing, &types_of(&["acme.a"])).unwrap();
        assert!(load(&reading).unwrap().known("acme.a"));

        writing
            .execute("INSERT INTO types (id, json) VALUES ('acme.b', '{}')", [])
            .unwrap();
        assert!(load(&reading).unwrap().known("acme.b"));
        writing
            .execute("UPDATE types SET id = 'acme.z' WHERE id = 'acme.a'", [])
            .unwrap();
        let updated = load(&reading).unwrap();
        assert!(updated.known("acme.z") && !updated.known("acme.a"));
        writing.execute("DELETE FROM types", []).unwrap();
        assert!(!load(&reading).unwrap().known("acme.z"));
    }

    #[test]
    fn rows_read_as_another_connection_commits_new_types_are_not_kept_under_the_old_stamp() {
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
        use std::sync::atomic::{AtomicBool, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite");
        let writing = store::open(&path).unwrap();
        let mut reading = store::open(&path).unwrap();
        let behind = store::open(&path).unwrap();
        {
            let _unread = uncached();
            store::replace_types(&writing, &types_of(&["acme.a"])).unwrap();
        }

        behind.execute_batch("BEGIN").unwrap();
        behind
            .query_row("SELECT count(*) FROM meta", [], |_| Ok(()))
            .unwrap();

        let committed = Arc::new(AtomicBool::new(false));
        let witnessed = committed.clone();
        reading
            .authorizer(Some(move |ctx: AuthContext<'_>| {
                if matches!(
                    ctx.action,
                    AuthAction::Read {
                        table_name: "types",
                        ..
                    }
                ) && !witnessed.swap(true, Ordering::SeqCst)
                {
                    store::replace_types(&writing, &types_of(&["acme.b"])).unwrap();
                }
                Authorization::Allow
            }))
            .unwrap();
        let read = load(&reading).unwrap();
        assert!(
            committed.load(Ordering::SeqCst),
            "the commit never came between the reads"
        );
        assert!(read.known("acme.b"));

        let old = load(&behind).unwrap();
        assert!(
            old.known("acme.a") && !old.known("acme.b"),
            "a catalog read across a commit was kept under the stamp from before it"
        );
    }

    #[test]
    fn a_catalog_follows_a_change_another_connection_to_the_store_commits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite");
        let mut writing = store::open(&path).unwrap();
        let reading = store::open(&path).unwrap();
        store::replace_types(&writing, &types_of(&["acme.a"])).unwrap();
        assert!(load(&reading).unwrap().known("acme.a"));

        store::replace_types(&writing, &types_of(&["acme.b"])).unwrap();
        let seen = load(&reading).unwrap();
        assert!(seen.known("acme.b") && !seen.known("acme.a"));

        let tx = writing.transaction().unwrap();
        store::replace_types(&tx, &types_of(&["acme.c"])).unwrap();
        assert!(load(&reading).unwrap().known("acme.b"));
        tx.rollback().unwrap();
        assert!(load(&reading).unwrap().known("acme.b"));
        assert!(load(&writing).unwrap().known("acme.b"));
    }

    type Told = Option<(Vec<String>, Vec<String>, bool)>;

    fn told(lineage: Option<Lineage>) -> Told {
        lineage.map(|lineage| (lineage.ancestors, lineage.roles, lineage.whole))
    }

    fn lineage_over_every_type(conn: &Connection, id: &str) -> Told {
        told(
            store::catalog_held(conn)
                .unwrap()
                .then(|| lineage_of(&held_types(conn).unwrap(), id))
                .flatten(),
        )
    }

    #[test]
    fn a_lineage_is_the_one_a_read_of_every_type_gives() {
        let mut types = vec![
            json!({ "id": "acme.root", "roles": ["container"] }),
            json!({ "id": "acme.mid", "parent": "acme.root", "roles": ["extra"] }),
            json!({ "id": "acme.leaf", "parent": "acme.mid", "roles": ["container"] }),
            json!({ "id": "acme.orphan", "parent": "acme.gone", "roles": ["container"] }),
            json!({ "id": "acme.under_orphan", "parent": "acme.orphan" }),
            json!({ "id": "acme.self", "parent": "acme.self" }),
            json!({ "id": "acme.a", "parent": "acme.b" }),
            json!({ "id": "acme.b", "parent": "acme.a", "roles": ["container"] }),
            json!({ "id": "acme.into_loop", "parent": "acme.a" }),
            json!({ "id": "acme.d0", "roles": ["container"] }),
        ];
        // Longer than a parent walk goes, so the cut is compared too.
        types.extend((1..70).map(
            |at| json!({ "id": format!("acme.d{at}"), "parent": format!("acme.d{}", at - 1) }),
        ));
        let ids: Vec<String> = types
            .iter()
            .map(|entry| entry["id"].as_str().unwrap().to_string())
            .chain(["acme.unknown".into(), "acme.gone".into()])
            .collect();
        let conn = held(Value::Array(types), json!([]));
        for id in &ids {
            assert_eq!(
                told(lineage(&conn, id).unwrap()),
                lineage_over_every_type(&conn, id),
                "{id}"
            );
        }

        let of = |id: &str| told(lineage(&conn, id).unwrap());
        let (ancestors, roles, whole) = of("acme.leaf").unwrap();
        assert_eq!(ancestors, ["acme.leaf", "acme.mid", "acme.root"]);
        assert_eq!(roles, ["container", "extra"]);
        assert!(whole);
        let (ancestors, _, whole) = of("acme.under_orphan").unwrap();
        assert_eq!(ancestors, ["acme.under_orphan", "acme.orphan", "acme.gone"]);
        assert!(!whole);
        let (ancestors, _, whole) = of("acme.into_loop").unwrap();
        assert_eq!(ancestors, ["acme.into_loop", "acme.a", "acme.b"]);
        assert!(!whole);
        let (ancestors, roles, whole) = of("acme.d69").unwrap();
        assert_eq!((ancestors.len(), roles.len(), whole), (64, 0, false));
        assert_eq!(of("acme.unknown"), None);

        let empty = store::open_in_memory().unwrap();
        assert_eq!(told(lineage(&empty, "acme.leaf").unwrap()), None);
        assert_eq!(lineage_over_every_type(&empty, "acme.leaf"), None);
    }

    #[test]
    fn a_lineage_is_read_in_one_snapshot() {
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite");
        let writing = store::open(&path).unwrap();
        let under = |root: &str| marfa_rules::wire::WireCatalog {
            types: serde_json::from_value(json!([
                { "id": root },
                { "id": "acme.leaf", "parent": root }
            ]))
            .unwrap(),
            edge_types: Vec::new(),
        };
        store::replace_catalog(&writing, &under("acme.old")).unwrap();
        let mut reading = store::open(&path).unwrap();
        let mut changed = false;
        // Replaces the catalog after the read has begun and before it takes a type's row.
        reading
            .authorizer(Some(move |ctx: AuthContext<'_>| {
                if matches!(
                    ctx.action,
                    AuthAction::Read {
                        table_name: "types",
                        column_name: "json"
                    }
                ) && !std::mem::replace(&mut changed, true)
                {
                    store::replace_catalog(&writing, &under("acme.new")).unwrap();
                }
                Authorization::Allow
            }))
            .unwrap();

        let ancestors = |conn| lineage(conn, "acme.leaf").unwrap().unwrap().ancestors;
        assert_eq!(ancestors(&reading), ["acme.leaf", "acme.old"]);
        // The witness: the replacement did commit while that read ran.
        assert_eq!(ancestors(&reading), ["acme.leaf", "acme.new"]);
    }

    #[test]
    fn a_lineage_reads_no_type_outside_its_chain() {
        let conn = held(
            json!([
                { "id": "acme.root" },
                { "id": "acme.leaf", "parent": "acme.root" },
                { "id": "acme.other" }
            ]),
            json!([]),
        );
        conn.execute("UPDATE types SET json = '[]' WHERE id = 'acme.other'", [])
            .unwrap();
        // The witness: a read that takes in that row is refused.
        assert!(held_types(&conn).is_err());

        let (ancestors, _, whole) = told(lineage(&conn, "acme.leaf").unwrap()).unwrap();
        assert_eq!(ancestors, ["acme.leaf", "acme.root"]);
        assert!(whole);
    }
}
