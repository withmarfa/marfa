use std::collections::{BTreeSet, HashSet};

use arc_swap::ArcSwap;
use rusqlite::Transaction;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::access::{self, Caller, Maker, Permission};
use super::catalog::{self, Catalog, Snapshot};
use super::mcp::webhook;
use super::oauth::{grants, store};
use super::refusal::{Code, Refusal, Result};
use super::unit::Unit;
use super::vendors::{self, Holder};
use super::webhooks::Subscription;
use super::{App, instance, items, keys, types, webhooks};

pub const MOST_REMOVED: usize = 1_000;
const REMOVED: &str = "app_data.delete";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Removal {
    pub items: usize,
    pub types: usize,
    pub remaining: usize,
}

impl Removal {
    fn add(&mut self, other: Removal) {
        self.items += other.items;
        self.types += other.types;
        self.remaining += other.remaining;
    }
}

fn makers_of(tx: &Transaction<'_>, sets: &[(String, Set)]) -> Result<Vec<Maker>> {
    let mut clients = BTreeSet::new();
    for (vendor, _) in sets {
        clients.extend(vendors::clients_of(tx, vendor)?);
    }
    let owner = instance::owner_id(tx)?;
    let mut makers = Vec::new();
    for client in &clients {
        makers.extend(keys::ids_of_app(tx, client)?.into_iter().map(Maker::Key));
        if let Some(owner) = &owner
            && let Some(consent) = store::consent(tx, client, owner)?
        {
            makers.push(Maker::Grant(consent.grant_id));
        }
    }
    Ok(makers)
}

pub const PAGED_CLI: &str = "`marfa apps vendors data delete <vendor> --confirm PURGE`";

pub(crate) fn over_cap(vendors: &str, total: usize, paged: &str) -> Refusal {
    Refusal::new(
        Code::BulkCapExceeded,
        format!(
            "{vendors}: {total} items, more than one write removes. Remove them first with {paged} for each, which takes them in pages."
        ),
    )
    .with_detail("cap", MOST_REMOVED)
}

#[derive(Clone, Debug)]
struct Set {
    all: Vec<String>,
    registered: Vec<String>,
}

fn set_of(tx: &Transaction<'_>, vendor: &str) -> Result<Set> {
    let registered = types::write::ids_under_vendor(tx, vendor)?;
    let mut all = items::types_under_vendor(tx, vendor)?;
    all.extend(registered.iter().cloned());
    all.sort();
    all.dedup();
    Ok(Set { all, registered })
}

fn reached_set(tx: &Transaction<'_>, caller: &Caller, vendor: &str, removing: bool) -> Result<Set> {
    let set = set_of(tx, vendor)?;
    caller.require_vendor_types(vendor, &set.all, removing, !set.registered.is_empty())?;
    Ok(set)
}

fn item_total(tx: &Transaction<'_>, types: &[String]) -> Result<usize> {
    let total: i64 = items::counts_of_types(tx, types)?
        .iter()
        .map(|(_, _, count)| count)
        .sum();
    Ok(usize::try_from(total).unwrap_or(usize::MAX))
}

struct Removable {
    registered: Vec<String>,
    dropping: Vec<Subscription>,
    dropped: Vec<String>,
}

/// The webhooks the removal deletes with the types: those any maker set on them.
fn removable_of(tx: &Transaction<'_>, sets: &[(String, Set)]) -> Result<Removable> {
    let registered: Vec<String> = sets
        .iter()
        .flat_map(|(_, set)| set.registered.iter().cloned())
        .collect();
    let dropping = webhooks::held_naming(tx, &makers_of(tx, sets)?, &registered)?;
    let dropped: Vec<String> = dropping.iter().map(|hook| hook.id.clone()).collect();
    Ok(Removable {
        registered,
        dropping,
        dropped,
    })
}

/// The webhooks that go with the types, once nothing else holds the types.
fn require_removable(
    tx: &Transaction<'_>,
    catalog: &Catalog,
    caller: &Caller,
    sets: &[(String, Set)],
) -> Result<Removable> {
    let removable = removable_of(tx, sets)?;
    types::write::require_set_free(
        tx,
        catalog,
        caller,
        &removable.registered,
        &removable.dropped,
    )?;
    Ok(removable)
}

fn remove_sets(
    unit: &Unit<'_, '_>,
    cache: &ArcSwap<Catalog>,
    sets: &[(String, Set)],
    removable: Removable,
) -> Result<Removal> {
    let tx = unit.tx();
    let Removable {
        registered,
        dropping,
        dropped,
    } = removable;
    let mut taken = Vec::with_capacity(sets.len());
    let mut budget = MOST_REMOVED;
    for (_, set) in sets {
        let items = items::write::purge_of_types(unit, cache, &set.all, budget)?;
        budget = budget.saturating_sub(items);
        taken.push(Removal {
            items,
            types: 0,
            remaining: item_total(tx, &set.all)?,
        });
    }
    if taken.iter().all(|removal| removal.remaining == 0) {
        webhooks::forget(unit, &dropping)?;
        types::write::delete_set(unit, cache, &registered, &dropped)?;
        for (removal, (_, set)) in taken.iter_mut().zip(sets) {
            removal.types = set.registered.len();
        }
    }
    let mut total = Removal::default();
    for (removal, (vendor, _)) in taken.iter().zip(sets) {
        unit.audit_also(
            REMOVED,
            "app_vendor",
            vendor,
            Some(json!({
                "removed_items": removal.items,
                "removed_types": removal.types,
                "remaining_items": removal.remaining,
            })),
        )?;
        total.add(*removal);
    }
    Ok(total)
}

pub(crate) fn remove_in(
    unit: &Unit<'_, '_>,
    cache: &ArcSwap<Catalog>,
    vendor: &str,
) -> Result<Removal> {
    unit.caller
        .require_vendor_data(unit.tx(), vendor, true, &unit.at)?;
    let set = reached_set(unit.tx(), &unit.caller, vendor, true)?;
    let sets = [(vendor.to_string(), set)];
    let catalog = catalog::current(cache, unit.tx(), Snapshot::Pending)?;
    let removable = require_removable(unit.tx(), &catalog, &unit.caller, &sets)?;
    remove_sets(unit, cache, &sets, removable)
}

#[derive(Clone, Debug)]
pub struct Sharer {
    pub client_id: String,
    pub name: String,
    pub signed_in: bool,
    pub keys: usize,
}

impl Sharer {
    pub fn to_json(&self) -> Value {
        json!({
            "client_id": self.client_id,
            "name": self.name,
            "signed_in": self.signed_in,
            "keys": self.keys,
        })
    }
}

#[derive(Clone, Debug)]
pub struct StillUsed {
    pub vendor: String,
    pub still_used_by: Vec<Sharer>,
}

impl StillUsed {
    pub fn to_json(&self) -> Value {
        json!({
            "vendor": self.vendor,
            "still_used_by": self.still_used_by.iter().map(Sharer::to_json).collect::<Vec<_>>(),
        })
    }
}

fn sharers(
    tx: &Transaction<'_>,
    vendor: &str,
    types: &[String],
    ending: &str,
    at: &str,
) -> Result<Vec<Sharer>> {
    let mut found = Vec::new();
    for client_id in vendors::clients_of(tx, vendor)? {
        if client_id == ending {
            continue;
        }
        let consent = store::standing_consent_of_client(tx, &client_id)?;
        let mut reaching = 0;
        for key in keys::all_of_app(tx, &client_id, at)? {
            let key = access::reaching(tx, &key)?;
            if Caller::Key(Box::new(key)).reads_vendor(vendor, types.iter().map(String::as_str)) {
                reaching += 1;
            }
        }
        if consent.is_none() && reaching == 0 {
            continue;
        }
        let name = match &consent {
            Some(consent) => grants::sign_in_name(tx, consent)?,
            None => store::client(tx, &client_id)?
                .map_or_else(|| client_id.clone(), |client| client.name()),
        };
        found.push(Sharer {
            client_id,
            name,
            signed_in: consent.is_some(),
            keys: reaching,
        });
    }
    Ok(found)
}

fn client_sets(
    tx: &Transaction<'_>,
    caller: &Caller,
    client_id: &str,
) -> Result<(Holder, Vec<(String, Set)>)> {
    let holder = Holder::App(client_id.to_string());
    let mut sets = Vec::new();
    for vendor in vendors::of_client(tx, client_id)? {
        caller.require_vendor_reach(tx, &vendor, &holder)?;
        let set = reached_set(tx, caller, &vendor, true)?;
        sets.push((vendor, set));
    }
    Ok((holder, sets))
}

struct Plan {
    holder: Holder,
    sets: Vec<(String, Set)>,
    removable: Removable,
}

/// What ending a client with its data removes, refused in the order every door shares: reach, the cap, then what holds the types.
fn plan_of_client(
    tx: &Transaction<'_>,
    catalog: &Catalog,
    caller: &Caller,
    client_id: &str,
    paged: &str,
) -> Result<Plan> {
    let (holder, sets) = client_sets(tx, caller, client_id)?;
    let mut total = 0;
    for (_, set) in &sets {
        total += item_total(tx, &set.all)?;
    }
    if total > MOST_REMOVED {
        let names: Vec<&str> = sets.iter().map(|(vendor, _)| vendor.as_str()).collect();
        return Err(over_cap(&names.join(", "), total, paged));
    }
    let removable = require_removable(tx, catalog, caller, &sets)?;
    Ok(Plan {
        holder,
        sets,
        removable,
    })
}

pub(crate) fn remove_of_client(
    unit: &Unit<'_, '_>,
    cache: &ArcSwap<Catalog>,
    client_id: &str,
) -> Result<Vec<StillUsed>> {
    unit.caller.require(Permission::ItemsPurge)?;
    let catalog = catalog::current(cache, unit.tx(), Snapshot::Pending)?;
    let Plan {
        sets, removable, ..
    } = plan_of_client(unit.tx(), &catalog, &unit.caller, client_id, PAGED_CLI)?;
    // Read before the removal, which deletes the types a key's map may name.
    let used = sets
        .iter()
        .map(|(vendor, set)| {
            Ok(StillUsed {
                vendor: vendor.clone(),
                still_used_by: sharers(unit.tx(), vendor, &set.all, client_id, &unit.at)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    remove_sets(unit, cache, &sets, removable)?;
    Ok(used)
}

fn counts_json(types: &[String], counts: &[(String, String, i64)]) -> Vec<Value> {
    types
        .iter()
        .map(|id| {
            let of = |state: &str| -> i64 {
                counts
                    .iter()
                    .filter(|(type_id, held, _)| type_id == id && held == state)
                    .map(|(_, _, count)| count)
                    .sum()
            };
            json!({
                "type": id,
                "active": of("active"),
                "archived": of("archived"),
                "trashed": of("trashed"),
            })
        })
        .collect()
}

#[derive(Clone, Debug)]
pub struct Held {
    pub vendor: String,
    pub client_id: Option<String>,
    pub types: Vec<Value>,
    pub items: usize,
    /// Links between the vendor's items and items the removal leaves, which it deletes.
    pub links: usize,
    /// Covers the registered types, the counts, the versions of the items one removal takes and the state of the links it deletes.
    pub digest: String,
}

impl Held {
    pub fn to_json(&self) -> Value {
        json!({
            "vendor": self.vendor,
            "client_id": self.client_id,
            "types": self.types,
            "items": self.items,
        })
    }

    pub fn removal_json(&self) -> Value {
        let mut shown = self.to_json();
        shown["links"] = self.links.into();
        shown
    }
}

/// The sets one removal takes, read with the walk the removal runs: the same items, and the links it deletes, each once.
fn held_of_sets(
    tx: &Transaction<'_>,
    holder: &Holder,
    sets: &[(String, Set)],
) -> Result<Vec<Held>> {
    let mut taken = HashSet::new();
    let walks = sets
        .iter()
        .map(|(_, set)| items::walked_of_types(tx, &set.all, MOST_REMOVED, &mut taken))
        .collect::<Result<Vec<_>>>()?;
    let going: HashSet<&str> = walks
        .iter()
        .flat_map(|walk| walk.items.iter().map(|(id, _)| id.as_str()))
        .collect();
    sets.iter()
        .zip(&walks)
        .map(|((vendor, set), walk)| {
            let counts = items::counts_of_types(tx, &set.all)?;
            let mut leaving: Vec<(&str, i64, &str)> = walk
                .links
                .iter()
                .filter(|link| {
                    !(going.contains(link.from.as_str()) && going.contains(link.to.as_str()))
                })
                .map(|link| (link.id.as_str(), link.version, link.fingerprint.as_str()))
                .collect();
            leaving.sort_unstable();
            let digest = hex::encode(Sha256::digest(
                json!([
                    vendor,
                    holder_id(holder),
                    set.registered,
                    counts,
                    walk.items,
                    leaving
                ])
                .to_string()
                .as_bytes(),
            ));
            let total: i64 = counts.iter().map(|(_, _, count)| count).sum();
            Ok(Held {
                vendor: vendor.clone(),
                client_id: holder_id(holder),
                types: counts_json(&set.all, &counts),
                items: usize::try_from(total).unwrap_or(usize::MAX),
                links: leaving.len(),
                digest,
            })
        })
        .collect()
}

pub struct Previewed {
    pub held: Held,
    /// Every webhook the removal deletes, whoever made it.
    pub dropping: Vec<Subscription>,
}

/// One vendor as its removal would take it. The digest also covers the webhooks the removal drops.
pub(crate) fn held(
    tx: &Transaction<'_>,
    caller: &Caller,
    vendor: &str,
    at: &str,
) -> Result<Previewed> {
    let holder = caller.require_vendor_data(tx, vendor, false, at)?;
    let set = reached_set(tx, caller, vendor, false)?;
    let sets = [(vendor.to_string(), set)];
    let mut held = held_of_sets(tx, &holder, &sets)?
        .pop()
        .ok_or_else(|| Refusal::internal("a vendor was read as no set"))?;
    let dropping = removable_of(tx, &sets)?.dropping;
    held.digest = hex::encode(Sha256::digest(
        json!([held.digest, webhook::bound(&dropping)])
            .to_string()
            .as_bytes(),
    ));
    Ok(Previewed { held, dropping })
}

pub(crate) fn remaining_for(
    tx: &Transaction<'_>,
    caller: &Caller,
    vendor: &str,
    at: &str,
) -> Result<Option<usize>> {
    let reached = caller
        .require_vendor_data(tx, vendor, false, at)
        .and_then(|_| reached_set(tx, caller, vendor, false));
    match reached {
        Ok(set) => item_total(tx, &set.all).map(Some),
        Err(refused) if refused.code == Code::InternalError => Err(refused),
        Err(_) => Ok(None),
    }
}

pub(crate) struct ClientHeld {
    pub data: Vec<(Held, StillUsed)>,
    /// Every webhook the removal deletes, whoever made it.
    pub dropping: Vec<Subscription>,
}

pub(crate) fn held_of_client(
    tx: &Transaction<'_>,
    catalog: &Catalog,
    caller: &Caller,
    client_id: &str,
    (at, paged): (&str, &str),
) -> Result<ClientHeld> {
    let Plan {
        holder,
        sets,
        removable,
    } = plan_of_client(tx, catalog, caller, client_id, paged)?;
    let data = held_of_sets(tx, &holder, &sets)?
        .into_iter()
        .zip(&sets)
        .map(|(held, (vendor, set))| {
            let used = StillUsed {
                vendor: vendor.clone(),
                still_used_by: sharers(tx, vendor, &set.all, client_id, at)?,
            };
            Ok((held, used))
        })
        .collect::<Result<_>>()?;
    Ok(ClientHeld {
        data,
        dropping: removable.dropping,
    })
}

pub async fn preview(
    app: &App,
    caller: &Caller,
    vendor: String,
) -> Result<(Previewed, Result<()>)> {
    let caller = caller.clone();
    let at = app.clock.stamp();
    app.db
        .read(move |tx| {
            let caller = caller.current(tx, &at)?;
            let previewed = held(tx, &caller, &vendor, &at)?;
            let removable = caller
                .require_vendor_data(tx, &vendor, true, &at)
                .and_then(|_| reached_set(tx, &caller, &vendor, true).map(|_| ()));
            Ok((previewed, removable))
        })
        .await
}

fn holder_id(holder: &Holder) -> Option<String> {
    match holder {
        Holder::App(client) => Some(client.clone()),
        Holder::Owner => None,
    }
}

pub async fn listed(
    app: &App,
    caller: &Caller,
    vendor: String,
    cursor: Option<String>,
    limit: i64,
) -> Result<Value> {
    let at = app.clock.stamp();
    items::reading(app, caller, move |read| {
        let holder = read
            .caller
            .require_vendor_data(read.tx, &vendor, false, &at)?;
        let set = reached_set(read.tx, &read.caller, &vendor, false)?;
        let counts = items::counts_of_types(read.tx, &set.all)?;
        let (data, next) = read.of_types_page(&set.all, cursor.as_deref(), limit)?;
        Ok(json!({
            "vendor": vendor,
            "client_id": holder_id(&holder),
            "types": counts_json(&set.all, &counts),
            "data": data,
            "next_cursor": next,
        }))
    })
    .await
}

pub async fn remove(app: &App, caller: &Caller, vendor: String) -> Result<Value> {
    let cache = app.catalog_handle();
    let named = vendor.clone();
    let removal = app
        .write(caller, REMOVED, move |unit| {
            remove_in(unit, &cache, &vendor)
        })
        .await?;
    if removal.types > 0 {
        app.publish_catalog().await;
    }
    Ok(json!({
        "vendor": named,
        "removed_items": removal.items,
        "removed_types": removal.types,
        "remaining_items": removal.remaining,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_type_counts_its_items_by_state_and_a_type_with_none_counts_zero() {
        let types = vec!["app.acme.a".to_string(), "app.acme.b".to_string()];
        let counts = vec![
            ("app.acme.a".to_string(), "active".to_string(), 2),
            ("app.acme.a".to_string(), "trashed".to_string(), 1),
        ];
        assert_eq!(
            counts_json(&types, &counts),
            vec![
                json!({ "type": "app.acme.a", "active": 2, "archived": 0, "trashed": 1 }),
                json!({ "type": "app.acme.b", "active": 0, "archived": 0, "trashed": 0 }),
            ]
        );
    }
}
