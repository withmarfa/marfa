#[cfg(test)]
use crate::Item;
use crate::items::item;
use crate::{
    Completeness, Found, ListFilters, Listing, SearchFilters, SearchHit, Sort, SortDirection,
    SortField, packed,
};

impl From<marfa_core::Completeness> for Completeness {
    fn from(completeness: marfa_core::Completeness) -> Self {
        match completeness {
            marfa_core::Completeness::Complete => Completeness::Complete,
            marfa_core::Completeness::Partial => Completeness::Partial,
            marfa_core::Completeness::Stale => Completeness::Stale,
        }
    }
}

#[cfg(test)]
impl Listing {
    pub(crate) fn items(&self) -> Vec<Item> {
        packed::unpack(&self.rows)
    }
}

pub(crate) fn listing(listed: marfa_core::Rows<(marfa_core::Item, marfa_core::Shown)>) -> Listing {
    Listing {
        completeness: listed.completeness.into(),
        rows: packed::pack(&listed.rows),
    }
}

pub(crate) fn found(found: marfa_core::Rows<(marfa_core::SearchHit, marfa_core::Shown)>) -> Found {
    Found {
        completeness: found.completeness.into(),
        hits: found
            .rows
            .into_iter()
            .map(|(hit, shown)| SearchHit {
                item: item(hit.item, shown),
                score: hit.score,
                snippet: hit.snippet,
            })
            .collect(),
    }
}

impl From<ListFilters> for marfa_core::ListFilters {
    fn from(filters: ListFilters) -> Self {
        marfa_core::ListFilters {
            types: filters.types,
            states: filters
                .states
                .map(|states| states.into_iter().map(Into::into).collect()),
            all_states: filters.all_states,
            tier: filters.tier.map(Into::into),
            tags: filters.tags,
            occurred_after: filters.occurred_after,
            occurred_before: filters.occurred_before,
            source: filters.source,
            updated_after: filters.updated_after,
            updated_before: filters.updated_before,
            filter: filters.filter,
            time_zone: filters.time_zone,
            beneath: filters.beneath,
            limit: filters.limit,
            offset: filters.offset,
        }
    }
}

impl Sort {
    pub(crate) fn named(self, filters: &marfa_core::ListFilters) -> Option<marfa_core::Sort> {
        marfa_core::Sort::named(
            self.field.map(|field| match field {
                SortField::CreatedAt => marfa_core::SortField::CreatedAt,
                SortField::UpdatedAt => marfa_core::SortField::UpdatedAt,
                SortField::OccurredAt => marfa_core::SortField::OccurredAt,
                SortField::LastActivityAt => marfa_core::SortField::LastActivityAt,
                SortField::Property { name } => marfa_core::SortField::Property(name),
            }),
            self.direction.map(|direction| match direction {
                SortDirection::Ascending => marfa_core::SortDirection::Ascending,
                SortDirection::Descending => marfa_core::SortDirection::Descending,
            }),
            filters,
        )
    }
}

impl From<SearchFilters> for marfa_core::SearchFilters {
    fn from(filters: SearchFilters) -> Self {
        marfa_core::SearchFilters {
            states: filters
                .states
                .map(|states| states.into_iter().map(Into::into).collect()),
            all_states: filters.all_states,
            types: filters.types,
            tier: filters.tier.map(Into::into),
            tags: filters.tags,
            source: filters.source,
            occurred_after: filters.occurred_after,
            occurred_before: filters.occurred_before,
            updated_after: filters.updated_after,
            updated_before: filters.updated_before,
            filter: filters.filter,
            time_zone: filters.time_zone,
            beneath: filters.beneath,
        }
    }
}
