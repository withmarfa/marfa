use std::collections::{BTreeSet, HashMap};

use marfa_rules::plugin::reserved_root;
use rusqlite::Transaction;
use serde_json::Value;

use super::intake::{LineFile, purged_link, sort_of};
use super::write::{Archive, lines};
use crate::app::access::{Caller, ConnectorRestore, Permission};
use crate::app::catalog::Catalog;
use crate::app::items::restored;
use crate::app::refusal::Result;
use crate::app::{connector_settings, connectors, items, mapping};

const MOST_NAMED: usize = 100;

pub(super) fn judge(
    tx: &Transaction<'_>,
    caller: &Caller,
    archive: &Archive,
    before: &Catalog,
) -> Result<()> {
    if caller.holds(Permission::ConnectorsManage) {
        return Ok(());
    }
    let registrations = &archive.registrations;
    let (plugins, settings) = connector_settings::restoring(
        tx,
        &registrations.connector_settings,
        &registrations.plugins,
    )?;
    caller.require_connector_restore(&ConnectorRestore {
        plugins,
        settings,
        mappings: registrations.mapped(),
        states: states(tx, archive)?,
        agreements: agreements(tx, archive)?,
        purged_links: purged_links(tx, archive)?,
        types: types(tx, caller, archive, before)?,
    })
}

/// The types of the items the restore would write that a connector acts on with no agreement: it
/// takes the record an item stands for from the item's link. A link is honored however old the
/// item is, so a type a plugin can register counts before any connector is installed.
fn types(
    tx: &Transaction<'_>,
    caller: &Caller,
    archive: &Archive,
    before: &Catalog,
) -> Result<Vec<String>> {
    let registered: HashMap<&str, &str> = archive
        .registrations
        .types
        .iter()
        .filter_map(|held| {
            let text = |key: &str| held.definition.get(key).and_then(Value::as_str);
            Some((text("id")?, text("link_field")?))
        })
        .collect();
    let link_field = |type_id: &str| {
        if before.holds(type_id) {
            before.link_field(type_id)
        } else {
            registered.get(type_id).copied()
        }
    };
    let sending = mapping::sending(tx, |kind| {
        kind.direction != "in" && link_field(&kind.own_type).is_some()
    })?;
    let own_type =
        |type_id: &str| reserved_root(type_id).is_none() && link_field(type_id).is_some();
    let acted_on = |(type_id, source): &&(String, String)| {
        // No app writes under a connector's source, whatever types it may write.
        let as_the_connector = sending
            .iter()
            .any(|(own, mapped)| source == own && mapped.reads(type_id));
        let shared = || {
            sending
                .iter()
                .any(|(_, mapped)| mapped.opens(type_id, source))
        };
        as_the_connector || (!caller.may_write_type(type_id) && (own_type(type_id) || shared()))
    };
    let sorts: BTreeSet<&(String, String)> = archive.sorts.iter().filter(acted_on).collect();
    if sorts.is_empty() {
        return Ok(Vec::new());
    }
    let mut found = BTreeSet::new();
    for line in lines(&archive.spools[LineFile::Items.slot()]) {
        let line = line?;
        let Some(sort) = sort_of(&line["item"]) else {
            continue;
        };
        if found.contains(&sort.0) || !sorts.contains(&sort) {
            continue;
        }
        let (type_id, source) = sort;
        if restored::held(tx, &line["item"], &source, link_field(&type_id))?.is_none() {
            found.insert(type_id);
            if found.len() == MOST_NAMED {
                break;
            }
        }
    }
    Ok(found.into_iter().collect())
}

fn states(tx: &Transaction<'_>, archive: &Archive) -> Result<Vec<String>> {
    let mut sources = BTreeSet::new();
    for (source, _) in &archive.registrations.states {
        if !connectors::holds_state(tx, source)? {
            sources.insert(source.clone());
        }
    }
    Ok(sources.into_iter().collect())
}

// Read a line at a time, never collected: an archive can carry an agreement for every item.
fn agreements(tx: &Transaction<'_>, archive: &Archive) -> Result<Vec<String>> {
    let mut sources = BTreeSet::new();
    for line in lines(&archive.spools[LineFile::Instance.slot()]) {
        let line = line?;
        let text = |key: &str| {
            line.pointer(&format!("/connector_agreement/{key}"))
                .and_then(Value::as_str)
        };
        let (Some(source), Some(item_id)) = (text("source"), text("item_id")) else {
            continue;
        };
        if sources.contains(source) || connectors::holds_agreement(tx, source, item_id)? {
            continue;
        }
        if archive.item_ids.contains(item_id) || items::type_of(tx, item_id)?.is_some() {
            sources.insert(source.to_string());
            if sources.len() == MOST_NAMED {
                break;
            }
        }
    }
    Ok(sources.into_iter().collect())
}

// The permission check asks this before the archive's items are written and the write asks it
// after, and an archived item the instance holds under another ID is not written: only the
// archive's own IDs give both the same answer.
pub(super) fn stores_purged_link(
    tx: &Transaction<'_>,
    archive: &Archive,
    source: &str,
    item_id: &str,
) -> Result<bool> {
    Ok(!archive.item_ids.contains(item_id)
        && items::type_of(tx, item_id)?.is_none()
        && !connectors::holds_purged_link(tx, source, item_id)?)
}

fn purged_links(tx: &Transaction<'_>, archive: &Archive) -> Result<Vec<String>> {
    let mut sources = BTreeSet::new();
    for line in lines(&archive.spools[LineFile::Instance.slot()]) {
        let Some((source, held)) = purged_link(&line?) else {
            continue;
        };
        if sources.contains(&source) || !stores_purged_link(tx, archive, &source, &held.item_id)? {
            continue;
        }
        sources.insert(source);
        if sources.len() == MOST_NAMED {
            break;
        }
    }
    Ok(sources.into_iter().collect())
}
