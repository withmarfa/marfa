use std::collections::HashMap;

use crate::http::Http;
use crate::model::{SliceTier, Tier};
use crate::slice::SliceQuery;
use crate::store;
use marfa_rules::catalog::Catalog;

/// `device/hydrate-listing-conflicted`.
pub(super) fn listings(types: &[String], query: Option<&SliceQuery>) -> Vec<String> {
    if query.is_some_and(|query| query.nothing) {
        return Vec::new();
    }
    let apart = query.is_some_and(SliceQuery::lists_conflicted_apart);
    types
        .iter()
        .flat_map(|declared| {
            let conflicted =
                apart.then(|| format!("{declared} {}", crate::slice::CONFLICTED_COPY_LISTING));
            std::iter::once(declared.clone()).chain(conflicted)
        })
        .collect()
}

pub(super) fn listing_of(key: &str) -> (&str, bool) {
    match key.strip_suffix(crate::slice::CONFLICTED_COPY_LISTING) {
        Some(declared) => (declared.trim_end(), true),
        None => (key, false),
    }
}

/// `None` where one count cannot say it: a slice at one tier naming a `system.*` type lists it at both.
pub(super) fn counted(
    http: &Http,
    types: &[String],
    tier: SliceTier,
    query: Option<&SliceQuery>,
) -> Option<HashMap<String, u64>> {
    if query.is_some_and(|query| query.nothing) {
        return Some(HashMap::new());
    }
    if tier != SliceTier::All && types.iter().any(|declared| store::is_system(declared)) {
        return None;
    }
    let hidden = types.iter().any(|declared| store::is_hidden(declared));
    let narrowing = query.map(|query| query.listing(false));
    http.counts_by_type(tier, hidden, narrowing.as_ref()).ok()
}

pub(super) fn expected(catalog: &Catalog, types: &[String], counts: &HashMap<String, u64>) -> u64 {
    counts
        .iter()
        .filter(|(row_type, _)| {
            store::slice_takes(
                catalog,
                types,
                SliceTier::All,
                row_type,
                Some(Tier::Library),
            )
        })
        .map(|(_, count)| count)
        .sum()
}

pub(super) fn listed_tier(declared: Option<&str>, tier: SliceTier) -> SliceTier {
    match declared {
        Some(declared) if store::is_system(declared) => SliceTier::All,
        _ => tier,
    }
}
