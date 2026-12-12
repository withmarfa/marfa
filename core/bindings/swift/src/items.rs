use crate::{Edge, Item, ItemDisplay, ItemState, Tier};

impl From<marfa_core::ItemDisplay> for ItemDisplay {
    fn from(display: marfa_core::ItemDisplay) -> Self {
        ItemDisplay {
            name: display.name,
            preview: display.preview,
        }
    }
}

impl From<Tier> for marfa_core::Tier {
    fn from(tier: Tier) -> Self {
        match tier {
            Tier::Library => marfa_core::Tier::Library,
            Tier::Feed => marfa_core::Tier::Feed,
        }
    }
}

impl From<marfa_core::Tier> for Tier {
    fn from(tier: marfa_core::Tier) -> Self {
        match tier {
            marfa_core::Tier::Library => Tier::Library,
            marfa_core::Tier::Feed => Tier::Feed,
        }
    }
}

impl From<ItemState> for marfa_core::ItemState {
    fn from(state: ItemState) -> Self {
        match state {
            ItemState::Active => marfa_core::ItemState::Active,
            ItemState::Archived => marfa_core::ItemState::Archived,
            ItemState::Trashed => marfa_core::ItemState::Trashed,
            ItemState::Revoked => marfa_core::ItemState::Revoked,
        }
    }
}

impl From<marfa_core::ItemState> for ItemState {
    fn from(state: marfa_core::ItemState) -> Self {
        match state {
            marfa_core::ItemState::Active => ItemState::Active,
            marfa_core::ItemState::Archived => ItemState::Archived,
            marfa_core::ItemState::Trashed => ItemState::Trashed,
            marfa_core::ItemState::Revoked => ItemState::Revoked,
        }
    }
}

/// `shown` is what the core's catalog says the item shows.
pub(crate) fn item(item: marfa_core::Item, shown: marfa_core::Shown) -> Item {
    Item {
        id: item.id,
        r#type: item.r#type,
        properties: item.properties.into(),
        state: item.state.into(),
        tier: item.tier.map(Into::into),
        version: item.version,
        schema_version: item.schema_version,
        source: item.source,
        source_id: item.source_id,
        occurred_at: item.occurred_at,
        created_at: item.created_at,
        updated_at: item.updated_at,
        last_activity_at: item.last_activity_at,
        tags: item.tags,
        capture_latitude: item.capture_latitude,
        capture_longitude: item.capture_longitude,
        trashed_at: item.trashed_at,
        restored_at: item.restored_at,
        read_only: item.read_only,
        title: shown.title,
        body: shown.body,
        unreadable_properties: shown.unreadable_properties,
        read_only_reason: item.read_only_reason,
    }
}

/// `unreadable_properties` is why the edge has none, where the read kept an edge whose stored properties it could not read.
pub(crate) fn edge(edge: marfa_core::Edge, unreadable_properties: Option<String>) -> Edge {
    Edge {
        id: edge.id,
        from_id: edge.from_id,
        to_id: edge.to_id,
        edge_type: edge.edge_type,
        properties: edge.properties.into(),
        version: edge.version,
        created_at: edge.created_at,
        updated_at: edge.updated_at,
        unreadable_properties,
    }
}

pub(crate) fn edge_page(page: marfa_core::EdgePage) -> crate::EdgePage {
    crate::EdgePage {
        edges: page
            .edges
            .into_iter()
            .map(|(held, why)| edge(held, why))
            .collect(),
        total: page.total,
        next_cursor: page.next_cursor,
    }
}
