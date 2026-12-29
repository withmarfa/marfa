//! What the server holds of the rows the fill did not bring, asked for together (`device/restored-read-together`).

use std::collections::VecDeque;

use super::*;
use crate::http::{BIN_READ_IDS, BULK_GET_LIMIT};
use crate::store::is_hidden;

/// Fewer rows take no more requests by themselves.
const FEWEST: usize = 3;

pub(super) struct Reads<'a> {
    core: &'a Core,
    pub(super) http: &'a Http,
    pub(super) stop: &'a AtomicBool,
    /// A lookup has to name a type the credential reads.
    lookup_type: String,
    whole_edge_types: Vec<String>,
    /// The items to be asked about, in that order, and whether each is known to be of a type a lookup answers for.
    wanted: VecDeque<(String, bool)>,
    /// `None` for an item the server lacks. A row is held only while its batch is judged.
    items: HashMap<String, Option<WireItemWithMetadata>>,
    edges_lacked: HashSet<String>,
}

impl<'a> Reads<'a> {
    pub(super) fn new(core: &'a Core, http: &'a Http, stop: &'a AtomicBool) -> Result<Self> {
        let conn = core.conn()?;
        Ok(Self {
            core,
            http,
            stop,
            lookup_type: store::restored::readable_type(&conn)?,
            whole_edge_types: store::whole_edge_types(&conn)?,
            wanted: VecDeque::new(),
            items: HashMap::new(),
            edges_lacked: HashSet::new(),
        })
    }

    /// Names the items asked about next, each with its type where that is known.
    pub(super) fn expect<'i>(&mut self, items: impl Iterator<Item = (&'i str, Option<&'i str>)>) {
        self.wanted = items
            .map(|(id, r#type)| (id.to_string(), r#type.is_some_and(|name| !is_hidden(name))))
            .collect();
    }

    pub(super) fn item(&mut self, id: &str) -> Result<Option<Item>> {
        let filled = filled_item(&*self.core.conn()?, id)?;
        match filled {
            Some(item) => Ok(Some(item)),
            None => self.served_item(id),
        }
    }

    /// Whatever the fill brought.
    pub(super) fn served_item(&mut self, id: &str) -> Result<Option<Item>> {
        self.ask_with(id)?;
        let row = match self.items.get(id) {
            Some(None) => None,
            Some(Some(_)) => self.items.remove(id).flatten(),
            None => {
                let row = read_item(self.http, self.stop, id)?;
                if row.is_none() {
                    self.items.insert(id.to_string(), None);
                }
                row
            }
        };
        row.map(|row| Item::from_wire(row.item, row.metadata.tags))
            .transpose()
    }

    /// `expect` names the from item of each edge judged.
    pub(super) fn edge(&mut self, held: &Edge) -> Result<Option<Edge>> {
        let filled = filled_edge(&*self.core.conn()?, &held.id)?;
        if filled.is_some() {
            return Ok(filled);
        }
        if self.lists_edges_like(held)? {
            self.edges_lacked.insert(held.id.clone());
        }
        self.served_edge(&held.id)
    }

    pub(super) fn removed_edge(&mut self, id: &str) -> Result<Option<Edge>> {
        let filled = filled_edge(&*self.core.conn()?, id)?;
        match filled {
            Some(edge) => Ok(Some(edge)),
            None => self.served_edge(id),
        }
    }

    pub(super) fn served_edge(&mut self, id: &str) -> Result<Option<Edge>> {
        if self.edges_lacked.contains(id) {
            return Ok(None);
        }
        let edge = read_server_edge(self.http, self.stop, id)?;
        if edge.is_none() {
            self.edges_lacked.insert(id.to_string());
        }
        Ok(edge)
    }

    /// A write answered since can have made the row.
    pub(super) fn forget(&mut self, id: &str) {
        self.items.remove(id);
        self.edges_lacked.remove(id);
    }

    /// Whether the fill would have brought the edge. It lists every edge of a type the slice names, and every edge of an item it lists, where an edge never changed still is.
    fn lists_edges_like(&mut self, held: &Edge) -> Result<bool> {
        let whole = self.whole_edge_types.contains(&held.edge_type);
        {
            let conn = self.core.conn()?;
            if !(whole || held.version <= 1)
                || store::refused_older(&conn, Subject::Edge, &held.id)?
            {
                return Ok(false);
            }
            if crate::reach::listed(&conn, &held.from_id)? {
                return Ok(true);
            }
        }
        self.ask_with(&held.from_id)?;
        Ok(match self.items.get(&held.from_id) {
            // The credential lists no edge of an item it cannot list.
            Some(Some(row)) => whole && row.listed == Some(true),
            Some(None) => true,
            None => false,
        })
    }

    /// Asks about the item together with those expected after it. One that no answer tells of is left to be read by itself.
    fn ask_with(&mut self, id: &str) -> Result<()> {
        if self.items.contains_key(id) {
            return Ok(());
        }
        let Some(at) = self.wanted.iter().position(|(wanted, _)| wanted == id) else {
            return Ok(());
        };
        self.wanted.drain(..at);
        self.items.retain(|_, row| row.is_none());
        let mut asked: Vec<(String, bool)> = Vec::new();
        {
            let conn = self.core.conn()?;
            while asked.len() < BULK_GET_LIMIT
                && let Some((id, visible)) = self.wanted.pop_front()
            {
                if !self.items.contains_key(&id)
                    && asked.iter().all(|(named, _)| *named != id)
                    && filled_item(&conn, &id)?.is_none()
                {
                    asked.push((id, visible));
                }
            }
        }
        if asked.len() < FEWEST {
            return Ok(());
        }
        let ids: Vec<String> = asked.iter().map(|(id, _)| id.clone()).collect();
        // A lookup names no reach, so the read under the reach that proves none was lost comes after it.
        let (r#type, named) = (self.lookup_type.clone(), ids.clone());
        let found = heard(ask_unless_stopped(self.stop, self.http, move |http| {
            http.items_looked_up(&r#type, &named)
        }))?;
        let Some(found) = found else {
            return Ok(());
        };
        let rows = heard(ask_unless_stopped(self.stop, self.http, move |http| {
            http.items_by_id_each(&ids)
        }))?;
        let Some(mut rows) = rows else {
            return Ok(());
        };
        let mut unsure = Vec::new();
        for (id, visible) in asked {
            match rows.remove(&id) {
                Some(Some(row)) => _ = self.items.insert(id, Some(row)),
                Some(None) => {}
                None if found.contains(&id) => {}
                None if visible => _ = self.items.insert(id, None),
                None => unsure.push(id),
            }
        }
        // A lookup leaves out a hidden item, which can be in the bin.
        for ids in unsure.chunks(BIN_READ_IDS) {
            let named = ids.to_vec();
            let binned = heard(ask_unless_stopped(self.stop, self.http, move |http| {
                http.ids_in_the_bin(&named.iter().map(String::as_str).collect::<Vec<_>>())
            }))?;
            let Some(binned) = binned else { continue };
            for id in ids.iter().filter(|id| !binned.contains(*id)) {
                self.items.insert(id.clone(), None);
            }
        }
        Ok(())
    }
}
