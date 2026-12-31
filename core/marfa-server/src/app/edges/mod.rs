pub mod bulk;
mod placed;
mod placement_names;
mod read;
mod rows;
pub mod write;

use marfa_rules::catalog;
use rusqlite::Transaction;
use serde::Serialize;
use serde_json::Value;

use super::catalog::Catalog;
use super::items::{answered_digest, with_properties};
use super::refusal::{Code, Refusal, Result};
use marfa_rules::fingerprint::Digest;

pub use placed::{directories, under_names};
pub(crate) use placement_names::{Named, fill as fill_placement_names, paths_of, placed_as};
pub use read::{Blocks, ItemListing, Listing, Reach, get, list, of_item};
pub(crate) use read::{counts, hydrate};
pub use rows::End;
pub(crate) use rows::{Store, fill_fingerprints};

#[derive(Clone, Debug)]
pub struct Edge {
    seq: i64,
    pub id: String,
    pub from_id: String,
    pub to_id: String,
    pub edge_type: String,
    pub properties: String,
    pub version: i64,
    pub created_at: String,
    pub updated_at: String,
    pub fingerprint: Option<Digest>,
}

#[derive(Serialize)]
struct EdgeHead<'a> {
    id: &'a str,
    from_id: &'a str,
    to_id: &'a str,
    edge_type: &'a str,
    version: i64,
    // `None` leaves the member out: an archive line holds none.
    #[serde(skip_serializing_if = "Option::is_none")]
    fingerprint: Option<Option<String>>,
    created_at: &'a str,
    updated_at: &'a str,
}

impl Edge {
    pub fn seq(&self) -> i64 {
        self.seq
    }

    pub fn answered(&self) -> Result<String> {
        self.printed(Some(answered_digest(self.fingerprint.as_ref())))
    }

    pub(crate) fn known_fingerprint(&self) -> Result<Digest> {
        match self.fingerprint {
            Some(digest) => Ok(digest),
            None => rows::content_digest(
                &self.edge_type,
                &self.from_id,
                &self.to_id,
                &self.properties,
            ),
        }
    }

    pub fn archive_line(&self) -> Result<String> {
        self.printed(None)
    }

    fn printed(&self, fingerprint: Option<Option<String>>) -> Result<String> {
        with_properties(
            &EdgeHead {
                id: &self.id,
                from_id: &self.from_id,
                to_id: &self.to_id,
                edge_type: &self.edge_type,
                version: self.version,
                fingerprint,
                created_at: &self.created_at,
                updated_at: &self.updated_at,
            },
            &self.properties,
        )
    }

    fn value(&self) -> Result<Value> {
        serde_json::from_str(&self.answered()?)
            .map_err(|_| Refusal::internal("an edge did not print"))
    }
}

fn not_found(id: &str) -> Refusal {
    Refusal::new(Code::EdgeNotFound, format!("Edge {id} not found"))
}

pub struct NamingHost {
    pub label: String,
    pub id: String,
    pub type_id: String,
    pub in_bin: bool,
}

pub fn naming_host(
    tx: &Transaction<'_>,
    catalog: &Catalog,
    id: &str,
    readable: &dyn Fn(&str) -> bool,
) -> Result<Option<NamingHost>> {
    Ok(rows::hosts_to_name_by(tx, id, &catalog.with_hosts_types())?
        .into_iter()
        .filter(|(_, _, type_id, _)| readable(type_id))
        .find_map(|(edge_type, id, type_id, in_bin)| {
            let label = catalog.edge_kind(&edge_type)?.label.clone();
            Some(NamingHost {
                label,
                id,
                type_id,
                in_bin,
            })
        }))
}

pub fn from_type_and_source(tx: &Transaction<'_>, id: &str) -> Result<Option<(String, String)>> {
    match rows::by_id(tx, id)? {
        Some(edge) => super::items::type_and_source_of(tx, &edge.from_id),
        None => Ok(None),
    }
}

pub fn count_of_type(tx: &Transaction<'_>, edge_type: &str) -> Result<i64> {
    rows::count_of_type(tx, edge_type)
}

pub(crate) fn targets_of(tx: &Transaction<'_>, id: &str, edge_type: &str) -> Result<Vec<String>> {
    let found = rows::leaving(tx, id, edge_type)?;
    Ok(found.into_iter().map(|edge| edge.to_id).collect())
}

pub(crate) fn sources_of(tx: &Transaction<'_>, id: &str, edge_type: &str) -> Result<Vec<String>> {
    let found = rows::arriving(tx, id, edge_type)?;
    Ok(found.into_iter().map(|edge| edge.from_id).collect())
}

pub fn types_at(tx: &Transaction<'_>, edge_type: &str, end: catalog::End) -> Result<Vec<String>> {
    rows::types_at(tx, edge_type, end)
}

pub fn holds_type_under_vendor(tx: &Transaction<'_>, vendor: &str) -> Result<bool> {
    rows::holds_type_under(tx, vendor, |type_id| {
        crate::app::vendors::vendor_of(type_id) == Some(vendor)
    })
}

pub struct Ended {
    pub edge: Edge,
    pub from: End,
    pub to: End,
    pub lending: Vec<String>,
}

pub fn with_ends(tx: &Transaction<'_>, after: i64, limit: i64) -> Result<Vec<Ended>> {
    rows::with_ends(tx, after, limit)?
        .into_iter()
        .map(|(edge, from, to)| {
            let lending =
                super::blobs::references::held(tx, super::blobs::references::Row::Edge(edge.seq))?
                    .into_iter()
                    .filter_map(|(hash, lends)| lends.then_some(hash))
                    .collect();
            Ok(Ended {
                edge,
                from,
                to,
                lending,
            })
        })
        .collect()
}
