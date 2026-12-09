//! [`write`] makes each check on the state its transaction commits, so a door, an inline write, a
//! bulk entry and a conflicted copy all meet the same rules.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use marfa_rules::catalog::{EdgeType, End, Lineage, lineage_of};
use marfa_rules::edges::{self, OnDelete, Proposed, Refused};
use marfa_rules::error::Code as RuleCode;
use marfa_rules::{names, number, validation};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::rows::{self, Landed, NewEdge, Store};
use super::{Edge, not_found};
use crate::app::App;
use crate::app::access::{Caller, Level};
use crate::app::base::Base;
use crate::app::blobs::references::{self, Naming, Row as Referencing};
use crate::app::catalog::{self, Catalog, Snapshot as Reading};
use crate::app::events::Event;
use crate::app::idempotency::{self, Claim, Need};
use crate::app::instance;
use crate::app::items::write::{Done, ruled, unknown_type};
use crate::app::items::{self, Item};
use crate::app::refusal::{Code, Refusal, Result};
use crate::app::unit::Unit;

const FOLDER_EDGE: &str = "in-folder";
const FOLDER_PATH: &str = "path";
const FOLDER_FORM: &str = "form";
const MAX_FOLDER_PATH: usize = 1024;
const FOLDER_TYPE: &str = "system.folder";

pub struct Writing<'a, 't, 'c> {
    pub unit: &'a Unit<'t, 'c>,
    pub catalog: &'a Catalog,
    pub claim: Option<&'a Claim>,
    pub audited: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Caller,
    /// Judged once every listed edge stands, so listing order decides nothing.
    Inline,
    Copy(i64),
    Link,
}

pub struct Create {
    pub id: Option<String>,
    pub from_id: String,
    pub to_id: String,
    pub edge_type: String,
    pub properties: Map<String, Value>,
    pub from_version: Option<Base>,
}

pub struct Update {
    pub id: String,
    pub version: Base,
    pub from_id: Option<String>,
    pub to_id: Option<String>,
    pub properties: Option<Map<String, Value>>,
}

pub struct Delete {
    pub id: String,
    pub version: Option<Base>,
    pub from_version: Option<Base>,
}

pub struct Named {
    pub item_id: String,
    pub other_id: String,
    pub name: String,
    pub version: i64,
}

pub enum Op {
    Create(Create),
    Update(Update),
    Delete(Delete),
    Link(Named),
    Unlink(Named),
}

pub enum Wrote {
    Created(Edge),
    Repeated(Edge),
    Updated(Edge),
    Deleted(Edge),
}

impl Wrote {
    pub fn edge(&self) -> &Edge {
        match self {
            Wrote::Created(edge)
            | Wrote::Repeated(edge)
            | Wrote::Updated(edge)
            | Wrote::Deleted(edge) => edge,
        }
    }
}

pub(crate) fn from_missing(id: &str) -> Refusal {
    Refusal::new(
        Code::ItemNotFound,
        format!("Edge from item not found: {id}"),
    )
}

pub(crate) fn to_missing(id: &str) -> Refusal {
    Refusal::new(Code::ItemNotFound, format!("Edge to item not found: {id}"))
}

fn unknown_kind(edge_type: &str) -> Refusal {
    Refusal::new(
        Code::EdgeTypeNotFound,
        format!("Unknown edge type: {edge_type}"),
    )
}

fn self_loop(kind: &EdgeType) -> Refusal {
    Refusal::new(
        Code::EdgeCycle,
        "An edge's from item and to item must be different items",
    )
    .with_detail("edge_type", kind.id.as_str())
}

fn refused(refusal: Refused, code: Code) -> Refusal {
    let mut answer = Refusal::new(code, refusal.message);
    if let Value::Object(details) = refusal.details {
        for (name, value) in details {
            answer = answer.with_detail(&name, value);
        }
    }
    answer
}

fn constraint(refusal: Refused) -> Refusal {
    refused(refusal, Code::EdgeConstraintViolation)
}

fn at_path(path: &str, message: String) -> Refusal {
    Refusal::validation(message.clone())
        .with_detail("errors", json!([{ "path": path, "message": message }]))
}

fn invalid_property(path: &str, message: String) -> Refusal {
    Refusal::new(Code::InvalidProperties, message.clone())
        .with_detail("errors", json!([{ "path": path, "message": message }]))
}

fn admitted(catalog: &Catalog, constraints: &[String], type_id: &str) -> bool {
    match lineage_of(catalog.types.rows(), type_id) {
        Some(lineage) => lineage_admits(&lineage, constraints),
        None => constraints.is_empty() || constraints.iter().any(|allowed| allowed == "*"),
    }
}

fn lineage_admits(lineage: &Lineage, constraints: &[String]) -> bool {
    lineage.admitted_by(constraints).unwrap_or(false)
}

/// The refusals of an edge that need only its ends' types, as a restore makes them: an end of a
/// type that is not registered is not judged, and a placement in a revoked folder stands.
pub(crate) fn judge_restored_ends(
    catalog: &Catalog,
    kind: &EdgeType,
    from: (&str, &str),
    to_type: &str,
) -> Result<()> {
    let (from_id, from_type) = from;
    let lineage = |type_id: &str| lineage_of(catalog.types.rows(), type_id);
    let held = lineage(from_type);
    if let Some(held) = &held
        && !lineage_admits(held, &kind.from_type_constraints)
    {
        return Err(constraint(edges::refused_end(kind, End::From, from_type)));
    }
    if let Some(to) = lineage(to_type)
        && !lineage_admits(&to, &kind.to_type_constraints)
    {
        return Err(constraint(edges::refused_end(kind, End::To, to_type)));
    }
    if kind.flat && held.is_some_and(|held| lineage_admits(&held, &kind.to_type_constraints)) {
        let mut nesting = edges::refused_nesting(&kind.id, from_id, from_type);
        nesting.message = format!(
            "Edge \"{}\" does not nest collections; use \"parent-of\" for hierarchy",
            kind.id
        );
        return Err(constraint(nesting));
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(crate) struct Endpoint<'a> {
    pub id: &'a str,
    pub type_id: &'a str,
    pub source: &'a str,
    pub state: &'a str,
}

impl<'a> From<&'a Item> for Endpoint<'a> {
    fn from(item: &'a Item) -> Self {
        Endpoint {
            id: &item.id,
            type_id: &item.type_id,
            source: &item.source,
            state: &item.state,
        }
    }
}

struct Stands<'a> {
    kind: &'a EdgeType,
    from: &'a Item,
    to_id: &'a str,
    properties: &'a Map<String, Value>,
    moving: Option<&'a str>,
    by: By,
}

impl<'a, 't, 'c> Writing<'a, 't, 'c> {
    pub(crate) fn of(
        unit: &'a Unit<'t, 'c>,
        catalog: &'a Catalog,
        claim: Option<&'a Claim>,
    ) -> Writing<'a, 't, 'c> {
        Writing {
            unit,
            catalog,
            claim,
            audited: true,
        }
    }

    pub(super) fn page(unit: &'a Unit<'t, 'c>, catalog: &'a Catalog) -> Writing<'a, 't, 'c> {
        Writing {
            unit,
            catalog,
            claim: None,
            audited: false,
        }
    }
}

impl<'c> Writing<'_, '_, 'c> {
    /// An edge type's ID wins over a reverse name.
    fn reverse_of(&self, name: &str) -> Option<&EdgeType> {
        if self.catalog.edge_kind(name).is_some() {
            return None;
        }
        self.catalog
            .edge_kinds()
            .find(|kind| kind.reverse_name.as_deref() == Some(name))
    }

    fn readable_item(&self, id: &str) -> Result<Option<Item>> {
        Ok(items::row(self.tx(), id)?
            .filter(|row| self.caller().may_read_item(&row.type_id, &row.source)))
    }

    /// An item keeps its version as it goes to the bin, so its state is asked too.
    fn require_unchanged(&self, named: &Named, missing: fn(&str) -> Refusal) -> Result<()> {
        let item = self
            .readable_item(&named.item_id)?
            .filter(|row| row.state != "trashed")
            .ok_or_else(|| missing(&named.item_id))?;
        items::require_version(&item, Some(Base::at(named.version)))
    }

    fn link(&self, named: Named, by: By) -> Result<Wrote> {
        let (from_id, to_id, edge_type, from_version) = match self.reverse_of(&named.name) {
            Some(kind) => {
                self.require_unchanged(&named, to_missing)?;
                (named.other_id, named.item_id, kind.id.clone(), None)
            }
            None => (
                named.item_id,
                named.other_id,
                named.name,
                Some(Base::at(named.version)),
            ),
        };
        self.create(
            Create {
                id: None,
                from_id,
                to_id,
                edge_type,
                properties: Map::new(),
                from_version,
            },
            by,
        )
    }

    fn unlink(&self, named: &Named) -> Result<Wrote> {
        let (from_id, to_id, edge_type) = match self.reverse_of(&named.name) {
            Some(kind) => {
                self.require_unchanged(named, to_missing)?;
                (&named.other_id, &named.item_id, kind.id.as_str())
            }
            None => {
                self.require_unchanged(named, from_missing)?;
                (&named.item_id, &named.other_id, named.name.as_str())
            }
        };
        let missing = || {
            Refusal::new(
                Code::EdgeNotFound,
                format!("The item has no {} edge to {}.", named.name, named.other_id),
            )
        };
        let held = rows::by_triple(self.tx(), from_id, to_id, edge_type)?.ok_or_else(missing)?;
        self.readable(&held.id).map_err(|refusal| {
            if refusal.code == Code::EdgeNotFound {
                missing()
            } else {
                refusal
            }
        })?;
        self.delete(Delete {
            id: held.id,
            version: None,
            from_version: None,
        })
    }

    fn caller(&self) -> &Caller {
        &self.unit.caller
    }

    fn tx(&self) -> &rusqlite::Transaction<'c> {
        self.unit.tx()
    }

    fn store(&self) -> Store<'_, 'c> {
        Store {
            tx: self.tx(),
            catalog: self.catalog,
        }
    }

    pub(super) fn note(&self, need: Need) {
        if let Some(claim) = self.claim {
            claim.note(need);
        }
    }

    pub(super) fn require_edge_write(&self, edge_type: &str) -> Result<()> {
        self.note(Need::Edge {
            name: edge_type.to_string(),
            write: true,
        });
        self.caller().require_edge(edge_type, Level::Write)
    }

    fn note_edge(&self, id: &str, from: &Item) {
        self.note(Need::EdgeSource {
            id: id.to_string(),
            type_id: from.type_id.clone(),
        });
    }

    pub(super) fn require_row_write(&self, row: &Item) -> Result<()> {
        self.note(Need::Item {
            id: row.id.clone(),
            type_id: row.type_id.clone(),
            write: true,
        });
        self.caller()
            .require_item_type(&row.type_id, &row.source, Level::Write)
    }

    pub(super) fn row_as_from(&self, id: &str) -> Result<Item> {
        self.note(Need::Reach);
        self.caller().require_reach()?;
        self.readable_item(id)?
            .filter(|row| row.state != "trashed")
            .ok_or_else(|| from_missing(id))
    }

    /// A row in the bin takes only a part arriving late, or a copy's link to it as its original.
    fn row_as_to(&self, kind: &EdgeType, id: &str, by: By) -> Result<Item> {
        let row = self.readable_item(id)?.ok_or_else(|| to_missing(id))?;
        let parts = OnDelete::of(Some(&kind.cascade_on_delete)) == OnDelete::WithHosts;
        if row.state == "trashed" && !parts && by != By::Link {
            return Err(to_missing(id));
        }
        self.note(Need::Item {
            id: row.id.clone(),
            type_id: row.type_id.clone(),
            write: false,
        });
        Ok(row)
    }

    fn readable(&self, id: &str) -> Result<(Edge, Item)> {
        self.note(Need::Reach);
        self.caller().require_reach()?;
        let held = rows::by_id(self.tx(), id)?;
        let Some(edge) = held else {
            return Err(not_found(id));
        };
        let from = items::row(self.tx(), &edge.from_id)?
            .ok_or_else(|| Refusal::internal("an edge outlived its from item"))?;
        if !self
            .caller()
            .may_read_edge_from(&edge.edge_type, &from.type_id, &from.source)
        {
            return Err(not_found(id));
        }
        self.note_edge(id, &from);
        Ok((edge, from))
    }

    fn judge_properties(
        &self,
        kind: &EdgeType,
        properties: &Map<String, Value>,
        by: By,
    ) -> Result<()> {
        if kind.id == FOLDER_EDGE {
            return judge_folder(properties);
        }
        if !matches!(by, By::Caller | By::Inline) {
            return Ok(());
        }
        let fields: BTreeMap<&str, &Value> = kind
            .properties
            .iter()
            .map(|field| (field.name.as_str(), &field.definition))
            .collect();
        validation::properties(&fields, properties, true).map_err(|error| {
            if error.code == RuleCode::InvalidProperties {
                let named: Vec<String> = error
                    .fields
                    .iter()
                    .map(|field| format!("{}: {}", field.path, field.message))
                    .collect();
                let errors: Vec<Value> = error
                    .fields
                    .iter()
                    .map(|field| json!({ "field": field.path, "message": field.message }))
                    .collect();
                Refusal::new(
                    Code::InvalidProperties,
                    format!(
                        "Invalid properties for edge \"{}\": {}",
                        kind.id,
                        named.join("; ")
                    ),
                )
                .with_detail("errors", errors)
                .with_detail("edge_type", kind.id.as_str())
            } else {
                ruled(error)
            }
        })
    }

    /// The refusals that read only the edge and its ends, in the order of `POST /edges`.
    fn judge_stated(
        &self,
        kind: &EdgeType,
        from: (&str, &str),
        to_id: &str,
        properties: &Map<String, Value>,
        by: By,
    ) -> Result<()> {
        if from.0 == to_id {
            return Err(self_loop(kind));
        }
        self.judge_properties(kind, properties, by)?;
        let to = self.row_as_to(kind, to_id, by)?;
        self.judge_cascade(kind, (&to).into())?;
        self.judge_ends(kind, from, (&to).into())
    }

    fn judge_cascade(&self, kind: &EdgeType, to: Endpoint<'_>) -> Result<()> {
        if OnDelete::of(Some(&kind.cascade_on_delete)) == OnDelete::Cascade {
            self.note(Need::CascadeTo {
                name: to.type_id.to_string(),
                under: Some(to.source.to_string()),
            });
            self.caller().require_cascade_onto(to.type_id, to.source)?;
        }
        Ok(())
    }

    fn judge(&self, edge: &Stands<'_>) -> Result<()> {
        let Stands {
            kind, from, to_id, ..
        } = *edge;
        if edge.by != By::Inline {
            let ends = (from.id.as_str(), from.type_id.as_str());
            self.judge_stated(kind, ends, to_id, edge.properties, edge.by)?;
        }
        let proposed = Proposed {
            edge_type: &kind.id,
            from: &from.id,
            to: to_id,
            moving: edge.moving,
        };
        let store = self.store();
        if edges::duplicate(&store, &proposed)?.is_some() {
            return Err(duplicate(&kind.id, &from.id, to_id));
        }
        if let Some(end) = edges::full_end(&store, kind, &proposed)? {
            let at = match end {
                End::From => &from.id,
                End::To => to_id,
            };
            return Err(constraint(edges::refused_cardinality(kind, end, at)));
        }
        if kind.acyclic && edges::closes_cycle(&store, &proposed, |held| held == kind.id)? {
            return Err(Refusal::new(
                Code::EdgeCycle,
                format!("Edge \"{}\" would close a cycle", kind.id),
            )
            .with_detail("edge_type", kind.id.as_str())
            .with_detail("from_id", from.id.as_str())
            .with_detail("to_id", to_id));
        }
        let parts =
            |held: &str| marfa_rules::edges::Graph::on_delete(&store, held) == OnDelete::WithHosts;
        if parts(&kind.id) && edges::closes_cycle(&store, &proposed, parts)? {
            return Err(refused(
                edges::refused_parts_cycle(&kind.id, &from.id, to_id),
                Code::EdgeCycle,
            ));
        }
        Ok(())
    }

    fn judge_ends(&self, kind: &EdgeType, from: (&str, &str), to: Endpoint<'_>) -> Result<()> {
        let (from_id, from_type) = from;
        if !admitted(self.catalog, &kind.from_type_constraints, from_type) {
            return Err(constraint(edges::refused_end(kind, End::From, from_type)));
        }
        if !admitted(self.catalog, &kind.to_type_constraints, to.type_id) {
            return Err(constraint(edges::refused_end(kind, End::To, to.type_id)));
        }
        if kind.id == FOLDER_EDGE && to.type_id == FOLDER_TYPE && to.state == "revoked" {
            return Err(Refusal::new(
                Code::EdgeConstraintViolation,
                format!("Folder {} is revoked and takes no new placement", to.id),
            )
            .with_detail("edge_type", kind.id.as_str())
            .with_detail("to_id", to.id)
            .with_detail("constraint", "revoked"));
        }
        if kind.flat && admitted(self.catalog, &kind.to_type_constraints, from_type) {
            let mut nesting = edges::refused_nesting(&kind.id, from_id, from_type);
            nesting.message = format!(
                "Edge \"{}\" does not nest collections; use \"parent-of\" for hierarchy",
                kind.id
            );
            return Err(constraint(nesting));
        }
        Ok(())
    }

    fn create(&self, create: Create, by: By) -> Result<Wrote> {
        if matches!(by, By::Caller | By::Inline) {
            check_id("from_id", &create.from_id)?;
            check_id("to_id", &create.to_id)?;
            if let Some(id) = &create.id {
                check_id("id", id)?;
            }
        }
        let from = self.row_as_from(&create.from_id)?;
        if by != By::Link {
            self.require_row_write(&from)?;
            self.require_edge_write(&create.edge_type)?;
        }
        items::require_version(&from, create.from_version)?;
        let held = match &create.id {
            Some(id) => rows::by_id(self.tx(), id)?,
            None => None,
        };
        if let Some(held) = &held
            && self.may_read(held)?
        {
            repeat(held, &create.from_id, &create.to_id, &create.edge_type)?;
            self.note_edge(&held.id, &from);
            return Ok(Wrote::Repeated(held.clone()));
        }
        let kind = self
            .catalog
            .edge_kind(&create.edge_type)
            .ok_or_else(|| unknown_kind(&create.edge_type))?;
        self.judge(&Stands {
            kind,
            from: &from,
            to_id: &create.to_id,
            properties: &create.properties,
            moving: None,
            by,
        })?;
        if let Some(held) = &held {
            return Err(Refusal::new(
                Code::IdReused,
                format!("Edge id {} already names a different edge", held.id),
            )
            .with_detail("existing_id", held.id.as_str()));
        }
        let inherited = match by {
            By::Copy(seq) => Some(references::held(self.tx(), Referencing::Edge(seq))?),
            By::Caller | By::Inline | By::Link => None,
        };
        let decided = references::decide(
            self.tx(),
            self.caller(),
            None,
            &create.properties,
            Naming {
                inherited: inherited.as_ref(),
                ..Naming::default()
            },
        )?;
        let minted = Uuid::now_v7().to_string();
        let edge = rows::insert(
            self.tx(),
            &NewEdge {
                id: create.id.as_deref().unwrap_or(&minted),
                from_id: &from.id,
                to_id: &create.to_id,
                edge_type: &create.edge_type,
                properties: &number::object(&create.properties),
                at: &self.unit.at,
            },
        )?;
        decided.apply(self.tx(), Referencing::Edge(edge.seq))?;
        announce(self.unit, "edge.created", &edge, &from, None)?;
        self.record(
            "edge.create",
            &edge.id,
            json!({
                "edge_type": edge.edge_type,
                "from_id": edge.from_id,
                "to_id": edge.to_id,
            }),
        )?;
        if matches!(by, By::Caller | By::Link) {
            self.settle(kind, &from, &edge.to_id)?;
        }
        self.note_edge(&edge.id, &from);
        Ok(Wrote::Created(edge))
    }

    pub(crate) fn restore(&self, line: &Value) -> Result<Option<String>> {
        let skip = |reason: &str| Ok(Some(reason.to_string()));
        let Some(edge) = line.get("edge").and_then(Value::as_object) else {
            return skip("malformed");
        };
        let text = |key: &str| edge.get(key).and_then(Value::as_str);
        let (Some(from_id), Some(to_id), Some(edge_type)) =
            (text("from_id"), text("to_id"), text("edge_type"))
        else {
            return skip("malformed");
        };
        let (Some(from), Some(to)) = (
            items::row(self.tx(), from_id)?,
            items::row(self.tx(), to_id)?,
        ) else {
            return skip("endpoint_missing");
        };
        if let Some(id) = text("id")
            && rows::by_id(self.tx(), id)?.is_some()
        {
            return skip("already_present");
        }
        let properties = edge
            .get("properties")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if let Err(refusal) = self.judge_restored(edge_type, &from, &to, &properties) {
            return skip(refusal.code.wire());
        }
        let instant = |key: &str| {
            text(key)
                .map(|held| marfa_rules::time::rfc3339(held, key))
                .transpose()
                .map_err(|_| Refusal::internal("a checked archive date does not read"))
        };
        let created_at = instant("created_at")?.unwrap_or_else(|| self.unit.at.clone());
        let updated_at = instant("updated_at")?.unwrap_or_else(|| created_at.clone());
        let minted = Uuid::now_v7().to_string();
        let written = rows::insert_restored(
            self.tx(),
            &NewEdge {
                id: text("id").unwrap_or(&minted),
                from_id,
                to_id,
                edge_type,
                properties: &number::object(&properties),
                at: &created_at,
            },
            edge.get("version").and_then(Value::as_i64).unwrap_or(1),
            &updated_at,
        )?;
        let lent = line
            .get("lending_blobs")
            .and_then(Value::as_array)
            .map(|listed| {
                listed
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        references::archived(&properties, &lent)
            .apply(self.tx(), Referencing::Edge(written.seq()))?;
        announce(self.unit, "edge.created", &written, &from, None)?;
        Ok(None)
    }

    fn judge_restored(
        &self,
        edge_type: &str,
        from: &Item,
        to: &Item,
        properties: &Map<String, Value>,
    ) -> Result<()> {
        if from.id == to.id {
            return Err(Refusal::new(
                Code::EdgeCycle,
                "An edge's from item and to item must be different items",
            ));
        }
        let proposed = Proposed {
            edge_type,
            from: &from.id,
            to: &to.id,
            moving: None,
        };
        let store = self.store();
        let held = edges::duplicate(&store, &proposed)?.is_some();
        let Some(kind) = self.catalog.edge_kind(edge_type) else {
            return if held {
                Err(duplicate(edge_type, &from.id, &to.id))
            } else {
                Ok(())
            };
        };
        if kind.id == FOLDER_EDGE {
            judge_folder(properties)?;
        }
        judge_restored_ends(self.catalog, kind, (&from.id, &from.type_id), &to.type_id)?;
        if held {
            return Err(duplicate(edge_type, &from.id, &to.id));
        }
        if let Some(end) = edges::full_end(&store, kind, &proposed)? {
            let at = match end {
                End::From => &from.id,
                End::To => &to.id,
            };
            return Err(constraint(edges::refused_cardinality(kind, end, at)));
        }
        if kind.acyclic && edges::closes_cycle(&store, &proposed, |held| held == kind.id)? {
            return Err(Refusal::new(
                Code::EdgeCycle,
                format!("Edge \"{}\" would close a cycle", kind.id),
            ));
        }
        let parts =
            |held: &str| marfa_rules::edges::Graph::on_delete(&store, held) == OnDelete::WithHosts;
        if parts(&kind.id) && edges::closes_cycle(&store, &proposed, parts)? {
            return Err(refused(
                edges::refused_parts_cycle(&kind.id, &from.id, &to.id),
                Code::EdgeCycle,
            ));
        }
        Ok(())
    }

    fn may_update(&self, edge: &Edge) -> Result<bool> {
        let Some(from) = items::row(self.tx(), &edge.from_id)? else {
            return Ok(false);
        };
        let caller = self.caller();
        Ok(caller.require_reach().is_ok()
            && caller.may_read_edge_from(&edge.edge_type, &from.type_id, &from.source)
            && caller
                .require_item_type(&from.type_id, &from.source, Level::Write)
                .is_ok()
            && caller.require_edge(&edge.edge_type, Level::Write).is_ok())
    }

    pub(super) fn may_read(&self, edge: &Edge) -> Result<bool> {
        Ok(items::type_of(self.tx(), &edge.from_id)?
            .is_some_and(|from| self.caller().may_read_edge(&edge.edge_type, &from)))
    }

    fn record(&self, action: &str, id: &str, details: Value) -> Result<()> {
        if self.audited {
            self.unit.audit_also(action, "edge", id, Some(details))?;
        }
        Ok(())
    }

    fn settle(&self, kind: &EdgeType, from: &Item, to_id: &str) -> Result<()> {
        if OnDelete::of(Some(&kind.cascade_on_delete)) != OnDelete::WithHosts {
            return Ok(());
        }
        items::settle_late_part(self.unit, self.catalog, &from.id, to_id)
    }

    fn update(&self, update: Update) -> Result<Wrote> {
        let (edge, from) = self.readable(&update.id)?;
        self.require_row_write(&from)?;
        self.require_edge_write(&edge.edge_type)?;
        if !update
            .version
            .holds(edge.version, edge.fingerprint.as_ref())
        {
            return Err(stale(&edge, update.version)?);
        }
        let new_from = update.from_id.filter(|id| *id != edge.from_id);
        let new_to = update.to_id.filter(|id| *id != edge.to_id);
        if let Some(id) = &new_from {
            check_id("from_id", id)?;
        }
        if let Some(id) = &new_to {
            check_id("to_id", id)?;
        }
        if new_from.is_some() && new_to.is_some() {
            return Err(at_path(
                "from_id",
                "An update moves one end of an edge at a time; delete it and create the edge wanted"
                    .to_string(),
            ));
        }
        let kind = self.catalog.edge_kind(&edge.edge_type);
        let moved = new_from.is_some() || new_to.is_some();
        if moved {
            let kind = kind.ok_or_else(|| unknown_kind(&edge.edge_type))?;
            let (field, kept) = if new_from.is_some() {
                ("from_id", End::To)
            } else {
                ("to_id", End::From)
            };
            if !kind.one_at(kept) {
                return Err(at_path(
                    field,
                    format!(
                        "Edge \"{}\" is {}, so the end that stays can hold more than this edge and there is none to replace; create the edge wanted and delete this one",
                        kind.id, kind.cardinality
                    ),
                ));
            }
        }
        let mut stands = from;
        if let Some(id) = &new_from {
            stands = self.row_as_from(id)?;
            self.require_row_write(&stands)?;
        }
        let to_id = new_to.as_deref().unwrap_or(&edge.to_id).to_string();
        if let (true, Some(kind)) = (moved, kind) {
            if stands.state == "trashed" {
                return Err(from_missing(&stands.id));
            }
            self.row_as_to(kind, &to_id, By::Caller)?;
        } else if update.properties.is_none() {
            return Err(Refusal::new(
                Code::MissingRequiredField,
                "properties is required where no end moves",
            )
            .with_detail("field", "properties"));
        }
        let mut properties = items::parsed(&edge.properties)?;
        properties.extend(update.properties.unwrap_or_default());
        match kind {
            Some(kind) if moved => self.judge(&Stands {
                kind,
                from: &stands,
                to_id: &to_id,
                properties: &properties,
                moving: Some(&edge.id),
                by: By::Caller,
            })?,
            Some(kind) => self.judge_properties(kind, &properties, By::Caller)?,
            None => {}
        }
        let decided = references::decide(
            self.tx(),
            self.caller(),
            Some(Referencing::Edge(edge.seq)),
            &properties,
            Naming::default(),
        )?;
        let written = rows::advance(
            self.tx(),
            &edge,
            &Landed {
                from_id: &stands.id,
                to_id: &to_id,
                properties: &number::object(&properties),
                at: &self.unit.at,
            },
        )?;
        decided.apply(self.tx(), Referencing::Edge(written.seq))?;
        if new_from.is_some() {
            instance::raise_reach(self.tx())?;
        }
        announce(self.unit, "edge.updated", &written, &stands, None)?;
        let details = if moved {
            json!({
                "edge_type": written.edge_type,
                "from_id": written.from_id,
                "to_id": written.to_id,
            })
        } else {
            json!({ "edge_type": written.edge_type })
        };
        self.record("edge.update", &written.id, details)?;
        if let (true, Some(kind)) = (moved, kind) {
            self.settle(kind, &stands, &written.to_id)?;
        }
        Ok(Wrote::Updated(written))
    }

    fn delete(&self, delete: Delete) -> Result<Wrote> {
        let (edge, from) = self.readable(&delete.id)?;
        self.require_row_write(&from)?;
        self.require_edge_write(&edge.edge_type)?;
        if let Some(named) = delete
            .version
            .filter(|named| !named.holds(edge.version, edge.fingerprint.as_ref()))
        {
            return Err(stale(&edge, named)?);
        }
        items::require_version(&from, delete.from_version)?;
        rows::delete(self.tx(), &edge)?;
        announce(self.unit, "edge.deleted", &edge, &from, None)?;
        self.record(
            "edge.delete",
            &edge.id,
            json!({ "edge_type": edge.edge_type }),
        )?;
        Ok(Wrote::Deleted(edge))
    }
}

fn check_id(field: &str, id: &str) -> Result<()> {
    validation::id(field, id).map_err(ruled)
}

pub(super) fn check_entry_ids(entry: &super::bulk::Entry) -> Result<()> {
    check_id("from_id", &entry.from_id)?;
    check_id("to_id", &entry.to_id)?;
    match &entry.id {
        Some(id) => check_id("id", id),
        None => Ok(()),
    }
}

fn duplicate(edge_type: &str, from_id: &str, to_id: &str) -> Refusal {
    Refusal::new(
        Code::EdgeConstraintViolation,
        format!("Edge \"{edge_type}\" already exists between these items"),
    )
    .with_detail("edge_type", edge_type)
    .with_detail("from_id", from_id)
    .with_detail("to_id", to_id)
    .with_detail("constraint", "duplicate")
}

fn stale(edge: &Edge, named: Base) -> Result<Refusal> {
    let message = if named.version == edge.version {
        format!(
            "The edge holds other content at version {} than the fingerprint names. Re-apply the \
             change over the edge returned here and send again.",
            edge.version
        )
    } else {
        format!(
            "Version {} is stale; the edge is now at version {}. Re-apply the change over the \
             edge returned here and send again.",
            named.version, edge.version
        )
    };
    Ok(Refusal::new(Code::VersionConflict, message).with_member("current", edge.value()?))
}

pub(super) fn repeat(held: &Edge, from: &str, to: &str, edge_type: &str) -> Result<()> {
    let mut differs = Vec::new();
    if held.from_id != from {
        differs.push("from_id");
    }
    if held.to_id != to {
        differs.push("to_id");
    }
    if held.edge_type != edge_type {
        differs.push("edge_type");
    }
    let Some((last, others)) = differs.split_last() else {
        return Ok(());
    };
    let named = if others.is_empty() {
        (*last).to_string()
    } else {
        format!("{} and {last}", others.join(", "))
    };
    Err(Refusal::new(
        Code::IdReused,
        format!(
            "Edge id {} already names an edge with a different {named}",
            held.id
        ),
    )
    .with_detail("existing_id", held.id.as_str())
    .with_detail("differs", differs))
}

fn has_folder_path_length(text: &str) -> bool {
    (1..=MAX_FOLDER_PATH).contains(&text.chars().count())
}

fn names_a_file_inside_folder(text: &str) -> bool {
    edges::depth_inside_folder(text).is_some_and(|depth| depth > 0)
}

pub(crate) fn folder_path_accepted(text: &str) -> bool {
    has_folder_path_length(text) && names_a_file_inside_folder(text)
}

fn judge_folder(properties: &Map<String, Value>) -> Result<()> {
    if let Some(other) = properties
        .keys()
        .find(|name| *name != FOLDER_PATH && *name != FOLDER_FORM)
    {
        return Err(invalid_property(
            &format!("properties.{other}"),
            format!("Edge \"{FOLDER_EDGE}\" declares no property \"{other}\""),
        ));
    }
    if properties
        .get(FOLDER_FORM)
        .is_some_and(|form| !form.is_object())
    {
        return Err(invalid_property(
            &format!("properties.{FOLDER_FORM}"),
            format!("Edge \"{FOLDER_EDGE}\" takes a \"{FOLDER_FORM}\" that is an object"),
        ));
    }
    let path = format!("properties.{FOLDER_PATH}");
    let text = properties.get(FOLDER_PATH).and_then(Value::as_str);
    let Some(text) = text.filter(|text| has_folder_path_length(text)) else {
        return Err(invalid_property(
            &path,
            format!(
                "Edge \"{FOLDER_EDGE}\" takes a \"{FOLDER_PATH}\" of 1 to {MAX_FOLDER_PATH} characters"
            ),
        ));
    };
    if !names_a_file_inside_folder(text) {
        return Err(invalid_property(
            &path,
            format!(
                "\"{text}\" is not a file inside the folder: write a path relative to its root, with \"/\" between names and no \"..\" name"
            ),
        ));
    }
    Ok(())
}

/// With a `claim`, the answer is recorded under it in the same transaction.
pub async fn run(app: &App, caller: &Caller, claim: Option<Claim>, op: Op) -> Result<Done> {
    let cache = app.catalog_handle();
    let action = match op {
        Op::Create(_) => "edge.create",
        Op::Update(_) => "edge.update",
        Op::Delete(_) => "edge.delete",
        Op::Link(_) => "edge.create",
        Op::Unlink(_) => "edge.delete",
    };
    app.write(caller, action, move |unit| {
        let catalog = catalog::current(&cache, unit.tx(), Reading::Pending)?;
        let writing = Writing::of(unit, &catalog, claim.as_ref());
        let done = match write(&writing, op, By::Caller)? {
            Wrote::Created(edge) => Done {
                status: 201,
                body: format!("{{\"edge\":{}}}", edge.answered()?),
            },
            Wrote::Repeated(edge) => Done {
                status: 200,
                body: format!("{{\"edge\":{},\"acknowledged\":true}}", edge.answered()?),
            },
            Wrote::Updated(edge) => Done {
                status: 200,
                body: format!("{{\"edge\":{}}}", edge.answered()?),
            },
            Wrote::Deleted(_) => Done {
                status: 200,
                body: "{\"ok\":true}".to_string(),
            },
        };
        if let Some(claim) = &claim {
            idempotency::complete(unit, claim, done.status, done.body.as_bytes())?;
        }
        Ok(done)
    })
    .await
}

pub fn write(writing: &Writing<'_, '_, '_>, op: Op, by: By) -> Result<Wrote> {
    match op {
        Op::Create(create) => writing.create(create, by),
        Op::Update(update) => writing.update(update),
        Op::Delete(delete) => writing.delete(delete),
        Op::Link(named) => writing.link(named, by),
        Op::Unlink(named) => writing.unlink(&named),
    }
}

pub(crate) fn announce(
    unit: &Unit<'_, '_>,
    event_type: &'static str,
    edge: &Edge,
    from: &Item,
    purged_with: Option<&str>,
) -> Result<()> {
    let also = purged_with.map_or_else(String::new, |id| {
        format!(",\"purged_with\":{}", Value::from(id))
    });
    unit.announce(&Event {
        event_type,
        item_id: &edge.from_id,
        type_id: &from.type_id,
        source: &from.source,
        payload: format!(
            "{{\"edge\":{},\"from_type\":{}{also}}}",
            edge.answered()?,
            Value::from(from.type_id.as_str())
        ),
    })
}

pub(crate) fn purge_edge(
    unit: &Unit<'_, '_>,
    edge: &Edge,
    from: &Item,
    purged_with: &str,
) -> Result<()> {
    rows::delete(unit.tx(), edge)?;
    announce(unit, "edge.deleted", edge, from, Some(purged_with))
}

pub(crate) fn touching(tx: &rusqlite::Transaction<'_>, id: &str) -> Result<Vec<Edge>> {
    rows::touching(tx, id)
}

#[derive(Debug)]
pub struct ReadEdge {
    pub id: String,
    pub base: Base,
}

pub type ReadEdges = Vec<ReadEdge>;

#[derive(Debug, Default)]
pub struct Inline {
    pub listed: Vec<(String, Vec<String>)>,
    pub reverse_names: bool,
    pub read: Vec<(String, ReadEdges)>,
}

type Forward<'i> = (&'i String, &'i Vec<String>);
type Reverse<'i, 'k> = (&'i String, &'k EdgeType, &'i Vec<String>);

fn by_direction<'i, 'k>(
    writing: &'k Writing<'_, '_, '_>,
    inline: &'i Inline,
) -> (Vec<Forward<'i>>, Vec<Reverse<'i, 'k>>) {
    let mut forward = Vec::new();
    let mut reverse = Vec::new();
    for (name, others) in &inline.listed {
        match writing.reverse_of(name).filter(|_| inline.reverse_names) {
            Some(kind) => reverse.push((name, kind, others)),
            None => forward.push((name, others)),
        }
    }
    (forward, reverse)
}

fn once(targets: &[String]) -> Vec<&String> {
    let mut seen = HashSet::new();
    targets
        .iter()
        .filter(|to| seen.insert(to.as_str()))
        .collect()
}

pub(crate) fn inline_gates(
    writing: &Writing<'_, '_, '_>,
    item: Endpoint<'_>,
    inline: &Inline,
) -> Result<()> {
    let (forward, reverse) = by_direction(writing, inline);
    for (name, others) in &inline.listed {
        for other in others {
            if validation::id("id", other).is_err() {
                let end = if reverse.iter().any(|(held, ..)| *held == name) {
                    "from"
                } else {
                    "to"
                };
                return Err(Refusal::new(
                    Code::InvalidId,
                    format!("Invalid {end} id in edges.{name}: {other}"),
                ));
            }
        }
    }
    let mut incoming = Vec::new();
    for (_, kind, others) in &reverse {
        // A caller that may not read the edge type is answered as if no edge stood.
        let visible = writing.caller().may_read_edge_type(&kind.id);
        for other in once(others).into_iter().filter(|other| **other != item.id) {
            if visible && rows::by_triple(writing.tx(), other, item.id, &kind.id)?.is_some() {
                writing
                    .readable_item(other)?
                    .ok_or_else(|| from_missing(other))?;
            } else {
                incoming.push((*kind, writing.row_as_from(other)?));
            }
        }
    }
    for (_, from) in &incoming {
        writing.require_row_write(from)?;
    }
    for (edge_type, _) in &forward {
        writing.require_edge_write(edge_type)?;
    }
    for (_, kind, _) in &reverse {
        writing.require_edge_write(&kind.id)?;
    }
    let mut named = Vec::new();
    for (edge_type, targets) in forward {
        if targets.is_empty() {
            continue;
        }
        let kind = writing
            .catalog
            .edge_kind(edge_type)
            .ok_or_else(|| unknown_kind(edge_type))?;
        let held = rows::leaving(writing.tx(), item.id, edge_type)?;
        let (new, kept): (Vec<&String>, Vec<&String>) = once(targets)
            .into_iter()
            .partition(|to| !held.iter().any(|edge| edge.to_id == **to));
        named.push((kind, new, kept));
    }
    for (kind, new, _) in &named {
        if new.iter().any(|to| **to == item.id) {
            return Err(self_loop(kind));
        }
    }
    for (_, kind, others) in &reverse {
        if others.iter().any(|other| other == item.id) {
            return Err(self_loop(kind));
        }
    }
    for (kind, new, _) in &named {
        if !new.is_empty() {
            writing.judge_properties(kind, &Map::new(), By::Inline)?;
        }
    }
    for (kind, _) in &incoming {
        writing.judge_properties(kind, &Map::new(), By::Inline)?;
    }
    let mut ends = Vec::new();
    for (kind, new, kept) in &named {
        for to in new {
            ends.push((*kind, writing.row_as_to(kind, to, By::Inline)?));
        }
        for to in kept {
            writing.readable_item(to)?.ok_or_else(|| to_missing(to))?;
        }
    }
    // An endpoint type can't be judged for an item of a type nothing registered.
    if inline.reverse_names && !writing.catalog.rules.known(item.type_id) {
        return Err(unknown_type(item.type_id));
    }
    for (kind, to) in &ends {
        writing.judge_cascade(kind, to.into())?;
        writing.judge_ends(kind, (item.id, item.type_id), to.into())?;
    }
    for (kind, from) in &incoming {
        writing.judge_cascade(kind, item)?;
        writing.judge_ends(kind, (&from.id, &from.type_id), item)?;
    }
    Ok(())
}

pub(crate) fn read_stale(
    writing: &Writing<'_, '_, '_>,
    item_id: &str,
    inline: &Inline,
) -> Result<bool> {
    for (edge_type, read) in &inline.read {
        let held = rows::leaving(writing.tx(), item_id, edge_type)?;
        let named: BTreeSet<(&str, i64)> = read
            .iter()
            .map(|edge| (edge.id.as_str(), edge.base.version))
            .collect();
        let stands: BTreeSet<(&str, i64)> = held
            .iter()
            .map(|edge| (edge.id.as_str(), edge.version))
            .collect();
        if named != stands {
            return Ok(true);
        }
        let proved = read.iter().all(|named| {
            held.iter()
                .any(|edge| edge.id == named.id && named.base.proves(edge.fingerprint.as_ref()))
        });
        if !proved {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn inline_differs(
    writing: &Writing<'_, '_, '_>,
    item_id: &str,
    inline: &Inline,
) -> Result<(bool, bool)> {
    let (forward, reverse) = by_direction(writing, inline);
    let mut outbound = false;
    for (edge_type, targets) in forward {
        let held = rows::leaving(writing.tx(), item_id, edge_type)?;
        let leaves = held.iter().any(|edge| !targets.contains(&edge.to_id));
        let adds = targets
            .iter()
            .any(|to| !held.iter().any(|edge| edge.to_id == *to));
        outbound |= leaves || adds;
    }
    let mut inbound = false;
    for (_, kind, others) in reverse {
        for other in others {
            inbound |= rows::by_triple(writing.tx(), other, item_id, &kind.id)?.is_none();
        }
    }
    Ok((outbound, inbound))
}

/// The edges `inline` replaces are judged only after the old ones go, so a replaced edge counts for
/// nothing against them.
pub(crate) fn inline_replace(
    writing: &Writing<'_, '_, '_>,
    from: &Item,
    inline: &Inline,
) -> Result<()> {
    let (forward, reverse) = by_direction(writing, inline);
    let mut wanted = Vec::new();
    for (edge_type, targets) in forward {
        let held = rows::leaving(writing.tx(), &from.id, edge_type)?;
        for edge in &held {
            if !targets.contains(&edge.to_id) {
                writing.delete(Delete {
                    id: edge.id.clone(),
                    version: None,
                    from_version: None,
                })?;
            }
        }
        for to in once(targets) {
            if !held.iter().any(|edge| edge.to_id == *to) {
                wanted.push((edge_type, to));
            }
        }
    }
    for (edge_type, to) in &wanted {
        writing.create(
            Create {
                id: None,
                from_id: from.id.clone(),
                to_id: (*to).clone(),
                edge_type: (*edge_type).clone(),
                properties: Map::new(),
                from_version: None,
            },
            By::Inline,
        )?;
    }
    for (_, kind, others) in reverse {
        for other in once(others) {
            if rows::by_triple(writing.tx(), other, &from.id, &kind.id)?.is_some() {
                continue;
            }
            writing.create(
                Create {
                    id: None,
                    from_id: other.clone(),
                    to_id: from.id.clone(),
                    edge_type: kind.id.clone(),
                    properties: Map::new(),
                    from_version: None,
                },
                By::Caller,
            )?;
        }
    }
    for (edge_type, to) in wanted {
        let binned = items::row(writing.tx(), &from.id)?.is_none_or(|row| row.state == "trashed");
        if binned {
            break;
        }
        if let Some(kind) = writing.catalog.edge_kind(edge_type) {
            writing.settle(kind, from, to)?;
        }
    }
    Ok(())
}

/// The edges `inline` replaces are not held, and an edge of a type no longer registered has no rule
/// to meet.
pub(crate) fn judge_retype(
    writing: &Writing<'_, '_, '_>,
    item: &Item,
    next_type: &str,
    inline: &[(String, Vec<String>)],
) -> Result<()> {
    let id = &item.id;
    for edge in rows::touching(writing.tx(), id)? {
        let Some(kind) = writing.catalog.edge_kind(&edge.edge_type) else {
            continue;
        };
        let replaced = edge.from_id == *id
            && inline.iter().any(|(edge_type, targets)| {
                *edge_type == edge.edge_type && !targets.contains(&edge.to_id)
            });
        if replaced {
            continue;
        }
        let name = &kind.id;
        if edge.from_id == *id && !admitted(writing.catalog, &kind.from_type_constraints, next_type)
        {
            let refusal = edges::refused_end(kind, End::From, next_type);
            return Err(constraint(Refused {
                message: format!(
                    "Item {id} can't become \"{next_type}\": {}",
                    lowered(&refusal)
                ),
                details: refusal.details,
            }));
        }
        if edge.to_id == *id && !admitted(writing.catalog, &kind.to_type_constraints, next_type) {
            let refusal = edges::refused_end(kind, End::To, next_type);
            return Err(constraint(Refused {
                message: format!(
                    "Item {id} can't become \"{next_type}\": {}",
                    lowered(&refusal)
                ),
                details: refusal.details,
            }));
        }
        if edge.from_id == *id
            && kind.flat
            && admitted(writing.catalog, &kind.to_type_constraints, next_type)
        {
            let refusal = edges::refused_nesting(name, id, next_type);
            return Err(constraint(Refused {
                message: format!(
                    "Item {id} can't become \"{next_type}\": edge \"{name}\" does not nest collections"
                ),
                details: refusal.details,
            }));
        }
    }
    Ok(())
}

fn lowered(refusal: &Refused) -> String {
    let mut message = refusal.message.clone();
    if let Some(first) = message.get_mut(0..1) {
        first.make_ascii_lowercase();
    }
    message
}

/// An edge the copy may not hold, or a `references` edge to one of `dropped`, is left out without a
/// word, so a repeat of the write owes nothing to what was left out.
pub(crate) fn copy_edges(
    writing: &Writing<'_, '_, '_>,
    original: &Item,
    copy: &Item,
    dropped: &[String],
    placed_in: Option<&str>,
) -> Result<()> {
    let writing = &Writing::of(writing.unit, writing.catalog, None);
    let store = writing.store();
    for edge in rows::touching(writing.tx(), &original.id)? {
        let Some(kind) = writing.catalog.edge_kind(&edge.edge_type) else {
            continue;
        };
        let outbound = edge.from_id == original.id;
        let on_delete = OnDelete::of(Some(&kind.cascade_on_delete));
        let written = match kind.written_from.end() {
            Some(end) => end == if outbound { End::From } else { End::To },
            None => outbound,
        };
        let other = if outbound { &edge.to_id } else { &edge.from_id };
        if !written
            || marfa_rules::edges::Graph::in_bin(&store, other)?
            || on_delete == OnDelete::Block
            || (outbound && on_delete == OnDelete::Cascade)
            || (outbound && kind.id == DERIVED_FROM)
            || (outbound && kind.id == REFERENCES && dropped.contains(other))
            || (outbound && kind.id == FOLDER_EDGE && Some(other.as_str()) == placed_in)
        {
            continue;
        }
        let (from_id, to_id) = if outbound {
            (copy.id.clone(), edge.to_id.clone())
        } else {
            (edge.from_id.clone(), copy.id.clone())
        };
        let made = writing.create(
            Create {
                id: None,
                from_id,
                to_id,
                edge_type: edge.edge_type.clone(),
                properties: items::parsed(&edge.properties)?,
                from_version: None,
            },
            By::Copy(edge.seq),
        );
        left_out(writing, made)?;
    }
    writing.create(
        Create {
            id: None,
            from_id: copy.id.clone(),
            to_id: original.id.clone(),
            edge_type: DERIVED_FROM.to_string(),
            properties: Map::new(),
            from_version: None,
        },
        By::Link,
    )?;
    Ok(())
}

/// The place in a folder that `POST /items` asks for a conflicted copy: `versions/copy-asked-placement`.
#[derive(Debug)]
pub struct AskedPlacement {
    pub folder: String,
    pub path: String,
    pub displacing: Vec<(String, i64)>,
}

/// Moves the placements `asked` lists at its path and answers the path the copy takes:
/// `versions/copy-asked-placement-displaced` and `-live-kept`.
pub(crate) fn make_room(writing: &Writing<'_, '_, '_>, asked: &AskedPlacement) -> Result<String> {
    let writing = &Writing::of(writing.unit, writing.catalog, None);
    let mut placed = Vec::new();
    for edge in rows::arriving(writing.tx(), &asked.folder, FOLDER_EDGE)? {
        if let Some(path) = placed_path(&edge)? {
            placed.push((edge, path));
        }
    }
    let mut taken: Vec<String> = placed.iter().map(|(_, path)| path.clone()).collect();
    let free = |taken: &[String], path: &str| {
        names::beside(path, |candidate| {
            taken.iter().any(|held| names::same_path(held, candidate))
        })
    };
    let mut there = Vec::new();
    for (edge, path) in &placed {
        if !names::same_path(path, &asked.path) {
            continue;
        }
        let listed = asked
            .displacing
            .iter()
            .any(|(id, version)| *id == edge.id && *version == edge.version);
        if !listed || !writing.may_update(edge)? {
            return Ok(free(&taken, &asked.path));
        }
        there.push((edge, path));
    }
    for (edge, path) in there {
        let to = free(&taken, path);
        taken.push(to.clone());
        writing.update(Update {
            id: edge.id.clone(),
            version: Base::at(edge.version),
            from_id: None,
            to_id: None,
            properties: Some(Map::from_iter([(FOLDER_PATH.to_string(), Value::from(to))])),
        })?;
    }
    Ok(asked.path.clone())
}

/// `versions/copy-asked-placement-refused`: refused as `POST /edges` refuses it, so the whole copy is.
pub(crate) fn place_copy(
    writing: &Writing<'_, '_, '_>,
    copy: &Item,
    folder: &str,
    path: String,
) -> Result<()> {
    let writing = &Writing::of(writing.unit, writing.catalog, None);
    writing.create(
        Create {
            id: None,
            from_id: copy.id.clone(),
            to_id: folder.to_string(),
            edge_type: FOLDER_EDGE.to_string(),
            properties: Map::from_iter([(FOLDER_PATH.to_string(), Value::from(path))]),
            from_version: None,
        },
        By::Caller,
    )?;
    Ok(())
}

/// The answer's `displaced` member: `versions/copy-asked-placement-answered`.
pub(crate) fn displaced(writing: &Writing<'_, '_, '_>, asked: &AskedPlacement) -> Result<String> {
    let mut shown = Vec::new();
    for (id, _) in &asked.displacing {
        let Some(edge) = rows::by_id(writing.tx(), id)? else {
            continue;
        };
        if edge.edge_type == FOLDER_EDGE && edge.to_id == asked.folder && writing.may_read(&edge)? {
            shown.push(edge.answered()?);
        }
    }
    Ok(format!(",\"displaced\":[{}]", shown.join(",")))
}

fn placed_path(edge: &Edge) -> Result<Option<String>> {
    Ok(items::parsed(&edge.properties)?
        .get(FOLDER_PATH)
        .and_then(Value::as_str)
        .and_then(names::cleaned))
}

/// Only a refusal of one edge leaves the copy going; a failed store ends it.
fn left_out(writing: &Writing<'_, '_, '_>, made: Result<Wrote>) -> Result<()> {
    match made {
        Err(refusal) if refusal.code.status() >= 500 || writing.tx().is_autocommit() => {
            Err(refusal)
        }
        _ => Ok(()),
    }
}

pub(crate) fn copy_references(
    writing: &Writing<'_, '_, '_>,
    copy: &Item,
    named: &[String],
) -> Result<()> {
    let writing = &Writing::of(writing.unit, writing.catalog, None);
    for to_id in named {
        let made = writing.create(
            Create {
                id: None,
                from_id: copy.id.clone(),
                to_id: to_id.clone(),
                edge_type: REFERENCES.to_string(),
                properties: Map::new(),
                from_version: None,
            },
            By::Caller,
        );
        left_out(writing, made)?;
    }
    Ok(())
}

const DERIVED_FROM: &str = "derived-from";
const REFERENCES: &str = "references";
