//! The write that commits a restored archive. Each step restores one kind of thing the archive
//! holds, in the order the later steps rely on.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::sync::Arc;

use arc_swap::ArcSwap;
use flate2::read::MultiGzDecoder;
use serde_json::{Value, json};

use super::connected::stores_purged_link;
use super::intake::{Ids, LINE_FILES, LineFile, Received, Registrations, bits, purged_link};
use super::{Confirmed, checks, judge};
use crate::app::access::{Permission, types_without_writer};
use crate::app::archive::ROW_VERSIONS_SINCE;
use crate::app::blobs::files::CHUNK;
use crate::app::blobs::references::Unproved;
use crate::app::blobs::restore::{self as blobs, Copy, Placed, Sealed};
use crate::app::blobs::{Hash, Scratch, no_working_file};
use crate::app::catalog::{self, Catalog, Snapshot};
use crate::app::edges::write::Writing;
use crate::app::events::fanout::newest;
use crate::app::faults::{Faults, HOLD_RESTORE_COMMIT, HOLD_RESTORE_ITEM};
use crate::app::items::restored::{self, Restored, Undeclared};
use crate::app::mcp::guard::Halt;
use crate::app::refusal::{Code, Refusal, Result};
use crate::app::unit::Unit;
use crate::app::{
    App, connector_settings, connectors, edge_types, instance, plugins, sources, stored, tables,
    types, vendors,
};

const SETTLE_EVERY: usize = 1000;

type Written = std::result::Result<(Value, Option<stored::Staged>), Halt>;

#[derive(Default)]
struct Counted {
    added: usize,
    skipped: usize,
    reasons: BTreeMap<String, usize>,
}

impl Counted {
    fn skip(&mut self, reason: &str) {
        self.skip_all(reason, 1);
    }

    fn skip_all(&mut self, reason: &str, count: usize) {
        if count > 0 {
            self.skipped += count;
            *self.reasons.entry(reason.to_string()).or_default() += count;
        }
    }
}

pub(super) fn lines(scratch: &Scratch) -> impl Iterator<Item = Result<Value>> {
    let file = BufReader::with_capacity(CHUNK, scratch.file());
    let mut reader = BufReader::with_capacity(CHUNK, MultiGzDecoder::new(file));
    let mut buffer = Vec::new();
    std::iter::from_fn(move || {
        loop {
            buffer.clear();
            match reader.read_until(b'\n', &mut buffer) {
                Ok(0) => return None,
                Ok(_) => {
                    let text = buffer.strip_suffix(b"\n").unwrap_or(&buffer);
                    if text.is_empty() {
                        continue;
                    }
                    return Some(serde_json::from_slice(text).map_err(|_| {
                        Refusal::internal("a checked line of a restore's spool does not read")
                    }));
                }
                Err(error) => return Some(Err(no_working_file(error))),
            }
        }
    })
}

pub(super) struct Archive {
    pub(super) registrations: Registrations,
    pub(super) spools: [Scratch; LINE_FILES.len()],
    pub(super) own_backup: bool,
    pub(super) sorts: BTreeSet<(String, String)>,
    files: BTreeSet<Hash>,
    bytes: HashSet<Hash>,
    snapshots: Ids,
    mark_types: HashMap<String, String>,
    pub(super) item_ids: Ids,
    skipped: Vec<String>,
    unknown_kinds: Vec<String>,
    version: u64,
}

impl Archive {
    pub(super) fn split(received: Received) -> (Archive, Vec<(Sealed, String)>) {
        let Received {
            manifest,
            registrations,
            spools,
            own_backup,
            unlisted,
            sorts,
            snapshots,
            mark_types,
            item_ids,
            carried,
            skipped,
            unknown_kinds,
            ..
        } = received;
        let mut files = unlisted;
        files.extend(
            manifest
                .files
                .keys()
                .filter_map(|hash| Hash::parse(hash).ok()),
        );
        let archive = Archive {
            registrations,
            spools,
            own_backup,
            sorts,
            files,
            bytes: carried
                .iter()
                .map(|(sealed, _)| sealed.hash.clone())
                .collect(),
            snapshots,
            mark_types,
            item_ids,
            skipped,
            unknown_kinds,
            version: manifest.version,
        };
        (archive, carried)
    }
}

/// The one write of a restore: everything it reads, taken before it is queued.
pub(super) struct Commit {
    archive: Arc<Archive>,
    started_at: String,
    copies: Vec<Copy>,
    replicates: bool,
    imported_blobs: usize,
    missing: Vec<String>,
    nowhere: HashSet<String>,
    cache: Arc<ArcSwap<Catalog>>,
    faults: Arc<Faults>,
    settings: Arc<App>,
    cap: usize,
    confirmed: Option<Confirmed>,
}

struct Registered {
    types_registered: usize,
    types_skipped: usize,
    types_kept: Vec<String>,
    edge_types: Counted,
    edge_types_kept: Vec<String>,
}

struct Connected {
    named: sources::Restored,
    plugins_added: usize,
    plugins_skipped: usize,
    connector_secrets_to_set: Vec<Value>,
    mappings_added: usize,
    mappings_skipped: usize,
}

struct Configured {
    restored_settings: stored::Restored,
    levers: stored::RestoredLevers,
}

struct Items {
    imported: usize,
    duplicates: usize,
    links_taken: Vec<Value>,
    written: HashMap<u128, i64>,
}

impl Items {
    fn wrote(&self, id: &str) -> bool {
        bits(id).is_some_and(|id| self.written.contains_key(&id))
    }
}

struct Done {
    registered: Registered,
    icons: Counted,
    connected: Connected,
    configured: Configured,
    states: Counted,
    bound: Counted,
    items: Items,
    blobs_not_lent: usize,
    edges: Counted,
    agreements: Counted,
    purged_links: Counted,
    rows_imported: usize,
    rows_skipped: usize,
    unwritable: Vec<String>,
}

impl Commit {
    /// Takes what the write reads while `placed` still holds the files it placed.
    pub(super) fn new(
        app: &Arc<App>,
        started_at: String,
        archive: Arc<Archive>,
        placed: &Placed,
        confirmed: Option<Confirmed>,
    ) -> Commit {
        Commit {
            archive,
            started_at,
            copies: placed.copies.clone(),
            replicates: placed.replicates,
            imported_blobs: placed.imported,
            missing: placed.missing.clone(),
            nowhere: placed.nowhere(),
            cache: app.catalog_handle(),
            faults: app.faults.clone(),
            settings: app.clone(),
            cap: app.bulk_cap(),
            confirmed,
        }
    }

    /// Halts, writing nothing, where the confirmation it was given no longer holds.
    pub(super) fn write(&self, unit: &Unit<'_, '_>) -> Result<Written> {
        let began = std::time::Instant::now();
        unit.caller
            .require_step_up(Permission::BackupsManage, &self.started_at)?;
        unit.fanning(false, |unit| {
            if let Some(Confirmed { guard, digest }) = &self.confirmed {
                if let Some(halt) = guard.check(unit, Some(digest))? {
                    return Ok(Err(halt));
                }
                guard.spend(unit, 1)?;
            }
            let tx = unit.tx();
            let (before, types_plan, edges_plan) = judge(
                tx,
                &self.settings,
                &unit.caller,
                &self.archive,
                &self.started_at,
            )?;
            let registered = self.register_types(unit, &before, types_plan, edges_plan)?;
            let catalog = catalog::current(&self.cache, tx, Snapshot::Pending)?;
            let icons = self.restore_icons(unit, &catalog)?;
            let connected = self.restore_connected(unit, &catalog)?;
            let configured = self.restore_configured(unit)?;
            let bound = self.restore_vendors(unit)?;
            // Before the restore's own records and items can count as the caller's proof.
            let unproved = self.unproved(unit)?;
            blobs::record(
                tx,
                &self.copies,
                self.replicates,
                &unit.caller.credential_handle(),
                &unit.at,
            )?;
            let judges_undeclared = !self.archive.own_backup;
            let archived_rules = (judges_undeclared && !registered.types_kept.is_empty())
                .then(|| types::write::archived_rules(&catalog, &self.archive.registrations.types));
            let undeclared = if judges_undeclared {
                Undeclared::Judged(archived_rules.as_ref())
            } else {
                Undeclared::Taken
            };
            let items = self.restore_items(unit, &catalog, &unproved, undeclared)?;
            let edges = self.restore_edges(unit, &catalog, &items, &unproved)?;
            let agreements = self.restore_agreements(unit)?;
            let purged_links = self.restore_purged_links(unit)?;
            let (rows_imported, rows_skipped) = self.restore_rows(unit, &catalog, &items)?;
            // After every step that announces: each document takes the newest event as the restore's
            // end, so an event announced later would read as made since.
            let states = self.restore_states(unit)?;
            // Asked after every row this restore writes, so it holds for what commits.
            let unwritable = match &configured.levers.allowlist {
                Some((listed, from)) => types_without_writer(tx, listed, from, &unit.at)?,
                None => Vec::new(),
            };
            let done = Done {
                registered,
                icons,
                connected,
                configured,
                states,
                bound,
                items,
                blobs_not_lent: unproved.met(),
                edges,
                agreements,
                purged_links,
                rows_imported,
                rows_skipped,
                unwritable,
            };
            let answer = self.answer(&done);
            unit.audit_set("restore_archive", Some(answer.clone()))?;
            let staged = done
                .configured
                .restored_settings
                .changed()
                .then(|| stored::stage(tx, &self.settings))
                .transpose()?;
            self.faults.hold_writing(HOLD_RESTORE_COMMIT);
            tracing::info!(
                held_ms = began.elapsed().as_millis() as u64,
                imported = done.items.imported,
                edges = done.edges.added,
                rows = done.rows_imported,
                "A restore wrote its archive"
            );
            Ok(Ok((answer, staged)))
        })
    }

    fn register_types(
        &self,
        unit: &Unit<'_, '_>,
        before: &Catalog,
        types_plan: types::write::Restoring,
        edges_plan: edge_types::Restoring,
    ) -> Result<Registered> {
        let mut edge_types = Counted {
            added: edges_plan.registered(),
            ..Counted::default()
        };
        edge_types.skip_all("already_registered", edges_plan.skipped);
        edge_types.skip_all(Code::TypeNotPermitted.wire(), edges_plan.refused);
        let registered = Registered {
            types_registered: types_plan.registered(),
            types_skipped: types_plan.skipped,
            types_kept: types_plan.kept.clone(),
            edge_types,
            edge_types_kept: edges_plan.kept.clone(),
        };
        types::write::write_restored(unit, &self.cache, before, types_plan)?;
        edge_types::write_restored(unit, edges_plan)?;
        Ok(registered)
    }

    fn unproved(&self, unit: &Unit<'_, '_>) -> Result<Unproved> {
        let Archive {
            own_backup,
            files,
            bytes,
            ..
        } = &*self.archive;
        if *own_backup || unit.caller.reads_every_blob() {
            return Ok(Unproved::default());
        }
        Unproved::of(unit.tx(), &unit.caller, files, bytes, &self.nowhere)
    }

    fn restore_icons(&self, unit: &Unit<'_, '_>, catalog: &Catalog) -> Result<Counted> {
        let registrations = &self.archive.registrations;
        for (type_id, _) in &registrations.icons {
            if !catalog.holds(type_id) {
                return Err(Refusal::new(
                    Code::InvalidSchema,
                    format!(
                        "The archive carries an icon for {type_id}, which neither the archive nor this instance registers."
                    ),
                ));
            }
        }
        let mut icons = Counted::default();
        let drawn: Vec<(String, String)> = registrations
            .icons
            .iter()
            .filter_map(|(id, icon)| match icon {
                Some(icon) => Some((id.clone(), icon.clone())),
                None => {
                    icons.skip("unknown_icon");
                    None
                }
            })
            .collect();
        let (added, held) = types::write::restore_icons(unit, catalog, &drawn)?;
        icons.added = added;
        icons.skip_all("already_set", held);
        Ok(icons)
    }

    fn restore_connected(&self, unit: &Unit<'_, '_>, catalog: &Catalog) -> Result<Connected> {
        let (tx, registrations) = (unit.tx(), &self.archive.registrations);
        let named = sources::restore(tx, &unit.at, &registrations.sources)?;
        let (plugins_recorded, plugins_skipped) =
            plugins::restore(tx, &registrations.plugins, &unit.at)?;
        let plugins_added = plugins_recorded.len();
        let connector_secrets_to_set = connector_settings::restore(
            tx,
            &registrations.connector_settings,
            &plugins_recorded,
            &unit.at,
        )?;
        let (mappings_added, mappings_skipped) = crate::app::mapping::restore(
            tx,
            &registrations.mappings,
            &plugins_recorded,
            &unit.at,
            &unit.caller,
            &catalog.rules,
        )?;
        Ok(Connected {
            named,
            plugins_added,
            plugins_skipped,
            connector_secrets_to_set,
            mappings_added,
            mappings_skipped,
        })
    }

    fn restore_configured(&self, unit: &Unit<'_, '_>) -> Result<Configured> {
        let (tx, registrations) = (unit.tx(), &self.archive.registrations);
        let at = self.settings.clock.latest();
        let restored_settings = stored::restore(
            tx,
            &self.settings,
            &registrations.settings,
            &registrations.secrets,
            registrations.exported_at.as_deref(),
            &at,
        )?;
        let levers = match &registrations.enforcement {
            None => stored::RestoredLevers::default(),
            Some(levers) => {
                stored::restore_enforcement(tx, levers, registrations.exported_at.as_deref(), &at)?
            }
        };
        Ok(Configured {
            restored_settings,
            levers,
        })
    }

    fn restore_states(&self, unit: &Unit<'_, '_>) -> Result<Counted> {
        let end = connectors::RestoreEnd {
            at: unit.at.clone(),
            event_id: newest(unit.tx())?,
        };
        let mut states = Counted::default();
        for (source, state) in &self.archive.registrations.states {
            if connectors::restore_state(unit.tx(), source, state, &end)? {
                states.added += 1;
            } else {
                states.skip("already_set");
            }
        }
        Ok(states)
    }

    fn restore_vendors(&self, unit: &Unit<'_, '_>) -> Result<Counted> {
        let tx = unit.tx();
        let mut bound = Counted::default();
        let by_app = unit.caller.app_client().is_some();
        for binding in &self.archive.registrations.vendors {
            if by_app {
                bound.skip("app_credential");
            } else if vendors::restore(tx, binding)? {
                bound.added += 1;
            } else {
                bound.skip("already_set");
            }
        }
        if bound.added + vendors::claim_from_types(tx, by_app)? > 0 {
            instance::raise_reach(tx)?;
        }
        Ok(bound)
    }

    fn restore_items(
        &self,
        unit: &Unit<'_, '_>,
        catalog: &Catalog,
        unproved: &Unproved,
        undeclared: Undeclared<'_>,
    ) -> Result<Items> {
        let (tx, spools, cap) = (unit.tx(), &self.archive.spools, self.cap);
        let retained_from = self.settings.clock.latest();
        let held = restored::held_snapshots(tx, self.archive.snapshots.each())?;
        let (mut imported, mut duplicates) = (0usize, 0usize);
        let mut links_taken = Vec::new();
        let mut written: HashMap<u128, i64> = HashMap::new();
        for (row, line) in lines(&spools[LineFile::Items.slot()]).enumerate() {
            let line = line?;
            checks::item(catalog, cap, &line, row + 1).map_err(|refused| refused.refusal)?;
            self.faults.hold_writing(HOLD_RESTORE_ITEM);
            match restored::restore(
                unit,
                catalog,
                &line,
                &self.archive.mark_types,
                unproved,
                &retained_from,
                undeclared,
            )? {
                Restored::Written(seq) => {
                    imported += 1;
                    if let Some(id) = line
                        .pointer("/item/id")
                        .and_then(Value::as_str)
                        .and_then(bits)
                    {
                        written.insert(id, seq);
                    }
                }
                Restored::LinkHeldBy(holder) if self.archive.item_ids.contains(&holder) => {
                    links_taken.push(json!({
                        "item_id": line.pointer("/item/id"),
                        "held_by": holder,
                    }));
                }
                Restored::Duplicate | Restored::LinkHeldBy(_) => duplicates += 1,
            }
            if (row + 1) % SETTLE_EVERY == 0 {
                restored::settle(tx, catalog)?;
            }
        }
        for (row, line) in lines(&spools[LineFile::Versions.slot()]).enumerate() {
            let line = line?;
            let key = checks::version(cap, &line, row + 1).map_err(|refused| refused.refusal)?;
            if let Some(seq) = bits(&key.item_id).and_then(|id| written.get(&id)) {
                restored::restore_version(tx, *seq, &line, &held)?;
            }
        }
        restored::settle(tx, catalog)?;
        Ok(Items {
            imported,
            duplicates,
            links_taken,
            written,
        })
    }

    fn restore_edges(
        &self,
        unit: &Unit<'_, '_>,
        catalog: &Catalog,
        items: &Items,
        unproved: &Unproved,
    ) -> Result<Counted> {
        let writing = Writing::of(unit, catalog, None);
        let gained = edge_types::taking_gained(catalog, &self.archive.registrations.edge_types);
        let believed = |edge_type: &str, from: &str, to: &str| {
            (self.archive.own_backup && !gained.contains(edge_type))
                || (items.wrote(from) && items.wrote(to))
        };
        let mut edges = Counted::default();
        for (row, line) in lines(&self.archive.spools[LineFile::Edges.slot()]).enumerate() {
            let line = line?;
            if let Err(refused) = checks::edge(catalog, self.cap, &line, row + 1, |_| None)
                && refused.skip.is_none()
            {
                return Err(refused.refusal);
            }
            match writing.restore(&line, believed, unproved)? {
                None => edges.added += 1,
                Some(reason) => edges.skip(&reason),
            }
        }
        Ok(edges)
    }

    fn restore_agreements(&self, unit: &Unit<'_, '_>) -> Result<Counted> {
        let mut agreements = Counted::default();
        for line in lines(&self.archive.spools[LineFile::Instance.slot()]) {
            let line = line?;
            let Some(agreement) = line.get("connector_agreement") else {
                continue;
            };
            let text = |key: &str| {
                agreement
                    .get(key)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
            };
            let record = agreement
                .get("record")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            let waiting = agreement
                .get("waiting")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if connectors::restore_agreement(
                unit.tx(),
                text("source"),
                text("item_id"),
                waiting,
                &record,
                agreement.get("link").and_then(Value::as_str),
                &unit.at,
            )? {
                agreements.added += 1;
            } else {
                agreements.skip("already_set");
            }
        }
        Ok(agreements)
    }

    fn restore_purged_links(&self, unit: &Unit<'_, '_>) -> Result<Counted> {
        let mut purged_links = Counted::default();
        for line in lines(&self.archive.spools[LineFile::Instance.slot()]) {
            let Some((source, held)) = purged_link(&line?) else {
                continue;
            };
            if stores_purged_link(unit.tx(), &self.archive, &source, &held.item_id)?
                && connectors::restore_purged_link(unit.tx(), &source, &held, &unit.at)?
            {
                purged_links.added += 1;
            } else {
                purged_links.skip("already_set");
            }
        }
        Ok(purged_links)
    }

    fn restore_rows(
        &self,
        unit: &Unit<'_, '_>,
        catalog: &Catalog,
        items: &Items,
    ) -> Result<(usize, usize)> {
        let mut restoring = tables::archive::Restoring::new(unit, catalog);
        let versioned = self.archive.version >= ROW_VERSIONS_SINCE;
        for (row, line) in lines(&self.archive.spools[LineFile::Rows.slot()]).enumerate() {
            let line = line?;
            let key = checks::row(&line, row + 1, versioned).map_err(|refused| refused.refusal)?;
            let holds = items.wrote(&key.item_id);
            restoring.row(&line, key, holds, versioned)?;
        }
        restoring.finish()
    }

    fn answer(&self, done: &Done) -> Value {
        let Done {
            registered,
            icons,
            connected,
            configured,
            states,
            bound,
            items,
            blobs_not_lent,
            edges,
            agreements,
            purged_links,
            rows_imported,
            rows_skipped,
            unwritable,
        } = done;
        let (restored_settings, levers) = (&configured.restored_settings, &configured.levers);
        let settings_kept: Vec<&String> =
            restored_settings.kept.iter().chain(&levers.kept).collect();
        let mut answer = json!({
            "imported": items.imported,
            "duplicates": items.duplicates,
            "edges_imported": edges.added,
            "edges_skipped": edges.skipped,
            "edges_skipped_reasons": edges.reasons,
            "blobs_imported": self.imported_blobs,
            "blobs_missing": self.missing,
            "types_registered": registered.types_registered,
            "types_skipped": registered.types_skipped,
            "edge_types_registered": registered.edge_types.added,
            "edge_types_skipped": registered.edge_types.skipped,
            "type_icons_added": icons.added,
            "type_icons_skipped": icons.skipped,
            "type_icons_skipped_reasons": icons.reasons,
            "sources_added": connected.named.added,
            "sources_skipped": connected.named.skipped,
            "sources_skipped_reasons": connected.named.reasons,
            "plugins_added": connected.plugins_added,
            "plugins_skipped": connected.plugins_skipped,
            "connector_mappings_added": connected.mappings_added,
            "connector_mappings_skipped": connected.mappings_skipped,
            "settings_added": restored_settings.stored.len(),
            "settings_stored": restored_settings.stored,
            "settings_skipped": restored_settings.skipped,
            "settings_kept": settings_kept,
            "settings_dropped": self.archive.registrations.dropped_settings,
            "settings_without_receiver": restored_settings.without_receiver,
            "secrets_to_set": restored_settings.secrets_to_set,
            "connector_secrets_to_set": connected.connector_secrets_to_set,
            "enforcement_added": levers.added,
            "enforcement_skipped": levers.skipped,
            "connector_states_added": states.added,
            "connector_states_skipped": states.skipped,
            "connector_agreements_added": agreements.added,
            "connector_agreements_skipped": agreements.skipped,
            "app_vendors_added": bound.added,
            "app_vendors_skipped": bound.skipped,
            "rows_imported": rows_imported,
            "rows_skipped": rows_skipped,
            "entries_skipped": self.archive.skipped,
            "line_kinds_skipped": self.archive.unknown_kinds,
        });
        // One literal of every member passes the macro's recursion limit.
        answer["blobs_not_lent"] = json!(blobs_not_lent);
        answer["connector_purged_links_added"] = json!(purged_links.added);
        answer["connector_purged_links_skipped"] = json!(purged_links.skipped);
        answer["links_taken"] = json!(items.links_taken);
        answer["types_kept"] = json!(registered.types_kept);
        answer["edge_types_kept"] = json!(registered.edge_types_kept);
        answer["edge_types_skipped_reasons"] = json!(registered.edge_types.reasons);
        if !unwritable.is_empty() {
            answer["types_without_writer"] = json!(unwritable);
        }
        answer
    }
}
