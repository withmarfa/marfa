use serde::{Deserialize, Serialize};

use crate::Result;
use crate::store;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Phase {
    Items,
    Edges,
    Pins,
    Replay,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Reached {
    pub(super) phase: Phase,
    pub(super) listing: Option<String>,
    pub(super) cursor: Option<String>,
    pub(super) pages: u64,
}

impl Reached {
    pub(super) fn first(types: &[String], edge_types: &[String]) -> Self {
        Self::after_items(types, edge_types, 0, 0)
    }

    pub(super) fn after_items(
        types: &[String],
        edge_types: &[String],
        index: usize,
        pages: u64,
    ) -> Self {
        match types.get(index) {
            Some(listing) => Reached {
                phase: Phase::Items,
                listing: Some(listing.clone()),
                cursor: None,
                pages,
            },
            None => Self::after_edges(edge_types, 0, pages),
        }
    }

    pub(super) fn after_edges(edge_types: &[String], index: usize, pages: u64) -> Self {
        match edge_types.get(index) {
            Some(listing) => Reached {
                phase: Phase::Edges,
                listing: Some(listing.clone()),
                cursor: None,
                pages,
            },
            None => Reached {
                phase: Phase::Pins,
                listing: None,
                cursor: None,
                pages,
            },
        }
    }

    pub(super) fn at(phase: Phase, pages: u64) -> Self {
        Reached {
            phase,
            listing: None,
            cursor: None,
            pages,
        }
    }

    pub(super) fn indices(
        &self,
        types: &[String],
        edge_types: &[String],
    ) -> Option<(usize, usize)> {
        let position = |listings: &[String]| {
            let named = self.listing.as_deref()?;
            listings.iter().position(|listing| listing == named)
        };
        match self.phase {
            Phase::Items => Some((position(types)?, 0)),
            Phase::Edges => Some((types.len(), position(edge_types)?)),
            Phase::Pins | Phase::Replay => Some((types.len(), edge_types.len())),
        }
    }

    pub(super) fn keep(&self, conn: &rusqlite::Connection) -> Result<()> {
        store::meta_set(
            conn,
            store::META_HYDRATE_RESUME,
            &serde_json::to_string(self)?,
        )
    }
}

pub(crate) fn listing(conn: &rusqlite::Connection) -> Result<bool> {
    let Some(reached) = store::meta_get(conn, store::META_HYDRATE_RESUME)? else {
        return Ok(false);
    };
    let reached: Reached = serde_json::from_str(&reached)?;
    Ok(matches!(reached.phase, Phase::Items | Phase::Edges))
}
