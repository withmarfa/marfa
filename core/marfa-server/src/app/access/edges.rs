use super::{Axis, Caller, Level};
use crate::app::refusal::Result;

impl Caller {
    pub fn may_read_edge(&self, edge_type: &str, from_type: &str) -> bool {
        self.may_read_edge_type(edge_type) && self.may_read_type(from_type)
    }

    pub fn may_read_edge_from(&self, edge_type: &str, from_type: &str, from_source: &str) -> bool {
        self.may_read_edge_type(edge_type) && self.may_read_item(from_type, from_source)
    }

    /// The edge map alone; an edge also takes a read of its from item.
    pub fn may_read_edge_type(&self, edge_type: &str) -> bool {
        self.level_on(Axis::Edge, edge_type) >= Level::Read
    }

    /// An edge that can take an item to the bin with another asks what writing that item asks.
    /// The reserved namespaces fence the item doors, not this one.
    pub fn require_taken(&self, type_id: &str) -> Result<()> {
        self.require_type_map(type_id, Level::Write)
    }
}
