use super::marks::{item_held, pinned};
use super::meta::{
    META_EVENT_CURSOR, META_HYDRATE_STATE, META_INSTANCE_ID, META_REFILL, META_SLICE_QUERY,
    META_SLICE_TIER, META_SLICE_TYPES, meta_get,
};
use super::reach::waiting_write_names;
use super::reads::items_by_ids;
use super::rows::{evict_item, whole_edge_types};
use crate::error::CoreError;
use crate::model::{Completeness, SliceTier, Tier};
use rusqlite::Connection;

pub const HYDRATE_IN_PROGRESS: &str = "in_progress";

pub fn hydration_complete(conn: &Connection) -> Result<bool, CoreError> {
    Ok(meta_get(conn, META_HYDRATE_STATE)?.as_deref() != Some(HYDRATE_IN_PROGRESS))
}

pub fn hydrated(conn: &Connection) -> Result<bool, CoreError> {
    if !hydration_complete(conn)? {
        return Ok(false);
    }
    let Some(cursor) = meta_get(conn, META_EVENT_CURSOR)? else {
        return Ok(false);
    };
    if !keeps_current(conn, &cursor)? {
        return Ok(false);
    }
    holds_slice(conn)
}

pub fn lapsed(conn: &Connection) -> Result<bool, CoreError> {
    let Some(cursor) = meta_get(conn, META_EVENT_CURSOR)? else {
        return Ok(false);
    };
    Ok(!keeps_current(conn, &cursor)? && hydration_complete(conn)? && holds_slice(conn)?)
}

fn keeps_current(conn: &Connection, cursor: &str) -> Result<bool, CoreError> {
    Ok(crate::reach::cursor(cursor).is_some()
        && meta_get(conn, crate::reach::FENCE)?.is_some_and(|f| crate::reach::valid_fence(&f))
        && meta_get(conn, META_INSTANCE_ID)?.is_some_and(|instance| !instance.is_empty()))
}

pub fn holds_slice(conn: &Connection) -> Result<bool, CoreError> {
    Ok(slice(conn)?.is_some_and(|(types, _)| !types.is_empty()))
}

pub fn slice_holds(
    conn: &Connection,
    catalog: &marfa_rules::catalog::Catalog,
    item: &crate::wire::WireItem,
) -> Result<bool, CoreError> {
    if pinned(conn, &item.id)? {
        return Ok(true);
    }
    let Some((types, tier)) = slice(conn)? else {
        return Ok(false);
    };
    let row_tier = Tier::parse_wire(item.tier.as_deref())?;
    Ok(crate::reach::listed(conn, &item.id)?
        && (slice_takes(catalog, &types, tier, &item.r#type, row_tier)
            || (item_held(conn, &item.id)?
                && slice_keeps_held(catalog, &types, tier, &item.r#type, row_tier))))
}

pub use marfa_rules::folder::declares_type;

pub use marfa_rules::query::EVERY_TYPE;

pub fn slice_takes(
    catalog: &marfa_rules::catalog::Catalog,
    types: &[String],
    tier: SliceTier,
    row_type: &str,
    row_tier: Option<Tier>,
) -> bool {
    let system = is_system(row_type);
    types.iter().any(|declared| {
        if declared == EVERY_TYPE {
            !is_hidden(row_type) && tier.takes(row_tier)
        } else {
            marfa_rules::folder::takes_type(catalog, declared, row_type)
                && (system || tier.takes(row_tier))
        }
    })
}

pub fn slice_keeps_held(
    catalog: &marfa_rules::catalog::Catalog,
    types: &[String],
    tier: SliceTier,
    row_type: &str,
    row_tier: Option<Tier>,
) -> bool {
    let system = is_system(row_type);
    types.iter().any(|declared| {
        if declared == EVERY_TYPE {
            !system && tier.takes(row_tier)
        } else {
            catalog.matches(declared, row_type) && (system || tier.takes(row_tier))
        }
    })
}

pub(crate) use marfa_rules::folder::{is_hidden, is_system};

pub fn slice_query(conn: &Connection) -> Result<Option<crate::slice::SliceQuery>, CoreError> {
    match meta_get(conn, META_SLICE_QUERY)? {
        Some(json) => serde_json::from_str(&json).map(Some).map_err(|error| {
            CoreError::Store(format!(
                "the store holds a slice query this build does not read: {error}"
            ))
        }),
        None => Ok(None),
    }
}

pub fn keeps_held(
    conn: &Connection,
    catalog: &marfa_rules::catalog::Catalog,
    id: &str,
) -> Result<bool, CoreError> {
    if pinned(conn, id)? {
        return Ok(true);
    }
    let takes = match (slice(conn)?, crate::reach::listed(conn, id)?) {
        (Some((types, tier)), true) => items_by_ids(conn, &[id.to_string()])?
            .pop()
            .is_some_and(|held| slice_keeps_held(catalog, &types, tier, &held.r#type, held.tier)),
        _ => false,
    };
    let query = slice_query(conn)?;
    // The scan of the queue grows with it, so it comes after what the item alone can say.
    if takes && query.is_none() || waiting_write_names(conn, id)? {
        return Ok(true);
    }
    match query {
        Some(query) if takes => crate::slice::judge_held(
            conn,
            catalog,
            &query,
            crate::slice::Reading::Holds,
            crate::slice::Scope::default(),
            id,
        ),
        _ => Ok(false),
    }
}

pub fn let_go_unless_kept(
    conn: &Connection,
    catalog: &marfa_rules::catalog::Catalog,
    id: &str,
) -> Result<bool, CoreError> {
    if keeps_held(conn, catalog, id)? {
        return Ok(false);
    }
    evict_item(conn, id, &whole_edge_types(conn)?)?;
    Ok(true)
}

pub fn slice(conn: &Connection) -> Result<Option<(Vec<String>, SliceTier)>, CoreError> {
    let Some(tier) = meta_get(conn, META_SLICE_TIER)? else {
        return Ok(None);
    };
    let Some(types) = meta_get(conn, META_SLICE_TYPES)? else {
        return Ok(None);
    };
    Ok(Some((serde_json::from_str(&types)?, slice_tier(&tier)?)))
}

pub fn slice_tier(stored: &str) -> Result<SliceTier, CoreError> {
    stored.parse().map_err(|_| {
        CoreError::Store(format!(
            "the store holds a slice tier this build does not read: {stored:?}"
        ))
    })
}

pub fn refuse_unless_hydrated(conn: &Connection) -> Result<(), CoreError> {
    if hydrated(conn)? {
        Ok(())
    } else {
        Err(CoreError::HydrationIncomplete)
    }
}

pub fn never_synced(conn: &Connection) -> Result<bool, CoreError> {
    Ok(hydration_complete(conn)? && !holds_slice(conn)?)
}

pub fn refuse_unless_usable(conn: &Connection) -> Result<(), CoreError> {
    if hydrated(conn)? || never_synced(conn)? {
        Ok(())
    } else {
        Err(CoreError::HydrationIncomplete)
    }
}

pub fn read_completeness(conn: &Connection) -> Result<Completeness, CoreError> {
    completeness_unless_expired(conn)?.ok_or(CoreError::HydrationIncomplete)
}

/// `None` where the copy is expired and not stale.
pub fn completeness_unless_expired(conn: &Connection) -> Result<Option<Completeness>, CoreError> {
    Ok(if hydrated(conn)? || never_synced(conn)? {
        Some(Completeness::Complete)
    } else if refilling(conn)? {
        Some(Completeness::Stale)
    } else if !hydration_complete(conn)? {
        Some(Completeness::Partial)
    } else {
        None
    })
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Refill {
    pub instance: String,
    pub reach: String,
    pub cursor: String,
    #[serde(default)]
    pub fingerprint: Option<String>,
}

pub fn refill(conn: &Connection) -> Result<Option<Refill>, CoreError> {
    Ok(meta_get(conn, META_REFILL)?.and_then(|json| serde_json::from_str(&json).ok()))
}

pub fn refilling(conn: &Connection) -> Result<bool, CoreError> {
    Ok(meta_get(conn, META_REFILL)?.is_some())
}

pub fn refuse_unless_writable(conn: &Connection) -> Result<Completeness, CoreError> {
    read_completeness(conn)
}

pub fn refuse_unless_whole(conn: &Connection) -> Result<(), CoreError> {
    refuse_unless_held(refuse_unless_writable(conn)?)
}

pub fn refuse_unless_held(completeness: Completeness) -> Result<(), CoreError> {
    match completeness {
        Completeness::Complete => Ok(()),
        Completeness::Stale | Completeness::Partial => Err(CoreError::HydrationIncomplete),
    }
}

/// Checks and reads under one snapshot, so a hydration another handle commits between them cannot slip in.
pub fn read_usable<T>(
    conn: &mut Connection,
    read: impl FnOnce(&Connection) -> Result<T, CoreError>,
) -> Result<T, CoreError> {
    let tx = conn.transaction()?;
    refuse_unless_usable(&tx)?;
    let answer = read(&tx)?;
    tx.commit()?;
    Ok(answer)
}

/// Reads rows and their completeness under one snapshot, so a hydration committed between the two cannot pair a mark with rows from another state.
pub fn read_marked<T>(
    conn: &mut Connection,
    read: impl FnOnce(&Connection, Completeness) -> Result<T, CoreError>,
) -> Result<T, CoreError> {
    let tx = conn.transaction()?;
    let completeness = read_completeness(&tx)?;
    let answer = read(&tx, completeness)?;
    tx.commit()?;
    Ok(answer)
}

pub fn held_or_refused<T>(
    found: Option<T>,
    completeness: Completeness,
) -> Result<Option<T>, CoreError> {
    match (found, completeness) {
        (None, Completeness::Partial) => Err(CoreError::HydrationIncomplete),
        (found, _) => Ok(found),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use marfa_rules::wire::WireCatalog;

    #[test]
    fn a_copy_of_every_type_keeps_the_app_row_it_holds_and_takes_no_other() {
        let dir = tempfile::tempdir().unwrap();
        let core = crate::Core::open(dir.path().join("core.sqlite"), None).unwrap();
        let conn = core.conn().unwrap();
        crate::store::meta_set(&conn, META_SLICE_TYPES, "[\"*\"]").unwrap();
        crate::store::meta_set(&conn, META_SLICE_TIER, "library").unwrap();
        crate::store::replace_catalog(
            &conn,
            &WireCatalog {
                types: vec![crate::store::testing::wire_type(
                    "app.acme.setting",
                    None,
                    Some("title"),
                )],
                edge_types: Vec::new(),
            },
        )
        .unwrap();
        let catalog = crate::catalog::load(&conn).unwrap();
        let row = |id: &str| {
            crate::store::testing::wire_item(
                id,
                "app.acme.setting",
                "active",
                "2026-01-01T00:00:00Z",
                serde_json::json!({ "title": id }),
            )
        };
        crate::store::put_server_item(&conn, &row("held"), Some(&[]), &catalog).unwrap();
        for id in ["held", "new"] {
            crate::reach::set_listed(&conn, id, true).unwrap();
        }

        assert!(slice_holds(&conn, &catalog, &row("held")).unwrap());
        assert!(!slice_holds(&conn, &catalog, &row("new")).unwrap());
    }
}
