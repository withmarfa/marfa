use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::MutexGuard;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{Folder, state};
use crate::drain::{DrainReport, ReadBack};
use crate::error::CoreError;
use crate::model::{
    BlockedReason, Edge, EdgeDraft, EdgeEdit, Item, ItemState, QueuedWrite, Subject, Verdict,
    WriteKind,
};
use crate::{Result, store};
use marfa_rules::catalog::Catalog;

/// The edge that says where an item's file sits in a folder, never written
/// in a file.
pub const PLACEMENT_EDGE: &str = "in-folder";

pub(super) const PATH_PROPERTY: &str = "path";

pub(crate) const META_REFUSED: &str = "folder_placements_refused";

pub(super) type Withheld = BTreeMap<String, Held>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Held {
    path: String,
    at: Option<(String, i64)>,
    // folder-files/placement-refusal-cleared: the path the placement named when its move was refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from: Option<String>,
    #[serde(skip)]
    hold: Hold,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Hold {
    #[default]
    Refused,
    // folder-files/unproven-copy-placed-held; until it lands, folder-files/unproven-copy-placed-landed.
    Copy {
        landed: bool,
    },
    // folder-files/placement-saved-unanswered
    Saved,
}

impl Held {
    pub(super) fn refused(&self) -> bool {
        self.hold == Hold::Refused
    }

    fn keeps(&self, path: &str) -> bool {
        same_path(&self.path, path) || self.hold == Hold::Copy { landed: false }
    }
}

const KEY_REREAD: Duration = Duration::from_secs(60);

const GIVE_WAY_REREAD: Duration = Duration::from_secs(60);

pub(super) struct KeyRead {
    state: Option<KeyState>,
    at: Instant,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct KeyState {
    id: Option<String>,
    grant: Option<String>,
}

impl KeyState {
    fn of(key: &Value) -> KeyState {
        KeyState {
            id: key.get("id").and_then(Value::as_str).map(str::to_string),
            grant: grant(key),
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Refused {
    key: Option<KeyState>,
    settings: i64,
    placements: Withheld,
}

pub(super) type Rank = (bool, bool, bool, i64, String, String);

fn asked_path(payload: &str) -> Option<String> {
    serde_json::from_str::<Value>(payload)
        .ok()
        .and_then(|body| {
            body.pointer("/properties/path")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
}

impl Folder {
    pub(super) fn placement(&self, item_id: &str) -> Result<Option<Edge>> {
        self.placement_in(&*self.core.conn()?, item_id)
    }

    pub(super) fn placement_in(
        &self,
        conn: &rusqlite::Connection,
        item_id: &str,
    ) -> Result<Option<Edge>> {
        store::refuse_unless_usable(conn)?;
        let mut placed: Vec<Edge> = store::edges_from(conn, item_id)?
            .into_iter()
            .filter(|edge| edge.edge_type == PLACEMENT_EDGE && edge.to_id == self.folder)
            .collect();
        placed.sort_by_key(rank_of);
        if placed.len() > 1 {
            // folder-files/placement-saved-unanswered
            for (at, edge) in placed.iter().enumerate() {
                if edge.version == 0 && saved_here(conn, &edge.id)? {
                    return Ok(Some(placed.swap_remove(at)));
                }
            }
        }
        Ok(placed.into_iter().next())
    }

    pub(super) fn placed_here(&self) -> Result<HashMap<String, Vec<Edge>>> {
        let mut placed: HashMap<String, Vec<Edge>> = HashMap::new();
        let trashed = [Value::from(ItemState::Trashed.as_str())];
        let binned: HashSet<String> =
            store::ids_where(&*self.core.conn()?, "items", "state = ?", "", "", &trashed)?
                .into_iter()
                .collect();
        for edge in self.core.edges_to(&self.folder)? {
            // folder-files/placement-bin-no-name
            if edge.edge_type != PLACEMENT_EDGE || binned.contains(&edge.from_id) {
                continue;
            }
            if let Some(path) = path_of(&edge).and_then(cleaned) {
                placed
                    .entry(marfa_rules::names::folded(&path))
                    .or_default()
                    .push(edge);
            }
        }
        for edges in placed.values_mut() {
            edges.sort_by_key(rank_of);
        }
        Ok(placed)
    }

    pub(super) fn place(&self, item_id: &str, path: &str, withheld: &Withheld) -> Result<bool> {
        self.core
            .queueing(|tx| self.place_in(tx, item_id, path, None, withheld))
    }

    pub(super) fn place_in(
        &self,
        conn: &rusqlite::Connection,
        item_id: &str,
        path: &str,
        form: Option<Value>,
        withheld: &Withheld,
    ) -> Result<bool> {
        if withheld.get(item_id).is_some_and(|held| held.keeps(path)) {
            return Ok(false);
        }
        if crate::fault::named("purge-before-placement").as_deref() == Some(item_id) {
            store::purge_item(conn, item_id)?;
        }
        if crate::fault::named("trash-before-placement").as_deref() == Some(item_id) {
            store::set_item_state(conn, item_id, ItemState::Trashed, &store::now_iso())?;
        }
        store::catalog_scope(conn, |conn| self.queue_placement(conn, item_id, path, form))
    }

    pub(super) fn end_placement(&self, item_id: &str, leaving: &str) -> Result<usize> {
        {
            let conn = self.core.conn()?;
            // folder-files/placement-kept-bin
            let held = store::held_state(&conn, item_id)?;
            if held.as_deref() == Some(ItemState::Trashed.as_str())
                || state::bound_beside(&conn, item_id, leaving)?
            {
                return Ok(0);
            }
        }
        if crate::fault::named("end-placement-fails").is_some() {
            return Err(CoreError::Store(
                "injected failure to end a placement".into(),
            ));
        }
        let mut ended = 0;
        for edge in self
            .core
            .edges_from(item_id)?
            .into_iter()
            .filter(|edge| edge.edge_type == PLACEMENT_EDGE && edge.to_id == self.folder)
        {
            match self.core.delete_edge(&edge.id) {
                Ok(_) => ended += 1,
                Err(CoreError::NotFound { .. }) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(ended)
    }

    fn queue_placement(
        &self,
        conn: &rusqlite::Connection,
        item_id: &str,
        path: &str,
        form: Option<Value>,
    ) -> Result<bool> {
        let mut properties = Map::new();
        properties.insert(PATH_PROPERTY.into(), Value::String(path.into()));
        if let Some(form) = form {
            properties.insert(super::form::FORM_PROPERTY.into(), form);
        }
        match self.placement_in(conn, item_id)? {
            Some(edge)
                if path_of(&edge).is_some_and(|held| marfa_rules::names::same(held, path)) =>
            {
                return Ok(false);
            }
            Some(edge) => {
                store::refuse_unless_whole(conn)?;
                crate::edge_writes::update_edge_in(
                    conn,
                    &edge.id,
                    &EdgeEdit {
                        properties,
                        base_version: Some(edge.version),
                        ..Default::default()
                    },
                )?;
            }
            // folder-sync/pull-gone-item-placement, folder-sync/pull-binned-item-placement
            None if store::held_state(conn, item_id)?
                .is_none_or(|state| state == ItemState::Trashed.as_str()) =>
            {
                return Ok(false);
            }
            None => {
                store::refuse_unless_whole(conn)?;
                let draft = EdgeDraft {
                    from_id: item_id.to_string(),
                    to_id: self.folder.clone(),
                    edge_type: PLACEMENT_EDGE.into(),
                    properties,
                    id: None,
                };
                crate::edge_writes::queue_edge(conn, &draft, &[])?;
            }
        }
        Ok(true)
    }

    pub(super) fn withheld(&self) -> Result<Withheld> {
        let mut withheld = self.refused_placements()?;
        let due = state::bound_placement_due(&*self.core.conn()?)?;
        for bound in due {
            if withheld.contains_key(&bound.item_id)
                || super::lines::text_held(&*self.core.conn()?, &bound)?
            {
                continue;
            }
            let landed = self.landed(&bound.item_id)?;
            withheld.insert(
                bound.item_id,
                Held {
                    path: bound.path,
                    at: None,
                    from: None,
                    hold: Hold::Copy { landed },
                },
            );
        }
        let conn = self.core.conn()?;
        for row in give_way_candidates(&conn, &self.folder)? {
            if made_with_its_item(&row)
                && let Some(item) = row.item_id
                && let Some(bound) = state::bound_to_item(&conn, &item)?
            {
                withheld.entry(item).or_insert(Held {
                    path: bound.path,
                    at: None,
                    from: None,
                    hold: Hold::Saved,
                });
            }
        }
        Ok(withheld)
    }

    fn landed(&self, item_id: &str) -> Result<bool> {
        Ok(self.core.get(item_id)?.is_some_and(|item| item.version > 0))
    }

    // folder-files/unproven-copy-placed: decided on the placement the copy's create answered with, as `add_copy_edges` waits for it.
    pub(super) fn place_landed_copies(&self) -> Result<bool> {
        let due = state::bound_placement_due(&*self.core.conn()?)?;
        if due.is_empty() {
            return Ok(false);
        }
        // Not `withheld`, which keeps each of these copies at its file's path.
        let refused = self.refused_placements()?;
        let mut queued = false;
        for bound in due {
            if super::lines::text_held(&*self.core.conn()?, &bound)?
                || !self.landed(&bound.item_id)?
            {
                continue;
            }
            if self.settle_placement_due(&bound.item_id)? {
                continue;
            }
            let at_file = self.placement(&bound.item_id)?.is_some_and(|edge| {
                path_of(&edge).is_some_and(|path| same_path(path, &bound.path))
            });
            if at_file || self.placement_unanswered(&*self.core.conn()?, &bound.item_id)? {
                continue;
            }
            if crate::fault::named("copy-placement-move-fails").is_some() {
                return Err(CoreError::Store(
                    "injected failure to move a copy's placement".into(),
                ));
            }
            queued |= self.place(&bound.item_id, &bound.path, &refused)?;
        }
        Ok(queued)
    }

    // folder-files/unproven-copy-placed-held
    fn settle_placement_due(&self, copy: &str) -> Result<bool> {
        let mut conn = self.core.conn()?;
        let tx = conn.transaction()?;
        let Some(mut bound) = state::bound_to_item(&tx, copy)? else {
            return Ok(false);
        };
        if !bound.bases.placement_due {
            return Ok(true);
        }
        let refused = match store::meta_get(&tx, META_REFUSED)? {
            Some(json) => serde_json::from_str::<Refused>(&json)
                .is_ok_and(|record| record.placements.contains_key(copy)),
            None => false,
        };
        let read_back = store::edges_from(&tx, copy)?
            .into_iter()
            .filter(|edge| edge.edge_type == PLACEMENT_EDGE && edge.to_id == self.folder)
            .min_by_key(rank_of)
            .is_some_and(|edge| {
                edge.version > 0 && path_of(&edge).is_some_and(|path| same_path(path, &bound.path))
            });
        if !refused && !(read_back && !self.placement_unanswered(&tx, copy)?) {
            return Ok(false);
        }
        bound.bases.placement_due = false;
        state::bind(&tx, &bound)?;
        tx.commit()?;
        Ok(true)
    }

    fn placement_unanswered(&self, conn: &rusqlite::Connection, copy: &str) -> Result<bool> {
        let rows = store::read_writes(
            conn,
            "WHERE kind IN (?1, ?2) AND item_id = ?3 AND to_id = ?4
               AND (verdict IS NULL OR verdict IN (?5, ?6))",
            [
                WriteKind::CreateEdge.as_str(),
                WriteKind::UpdateEdge.as_str(),
                copy,
                self.folder.as_str(),
                Verdict::Blocked.as_str(),
                Verdict::Dead.as_str(),
            ],
        )?;
        for row in rows {
            if places_by(conn, &self.folder, &row)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn refused_placements(&self) -> Result<Withheld> {
        let Some(mut refused) = self.refused()? else {
            return Ok(Withheld::new());
        };
        let before = refused.placements.len();
        let mut kept = Withheld::new();
        let mut moved_on = Vec::new();
        for (item, held) in std::mem::take(&mut refused.placements) {
            if store::item_held(&*self.core.conn()?, &item)? && self.unmoved(&item, &held)? {
                kept.insert(item, held);
            } else {
                moved_on.push(item);
            }
        }
        refused.placements = kept;
        if refused.placements.len() != before {
            self.keep_refused(&refused)?;
            self.release(moved_on)?;
        }
        Ok(refused.placements)
    }

    fn release(&self, items: impl IntoIterator<Item = String>) -> Result<()> {
        self.released
            .lock()
            .map_err(|_| CoreError::Store("the released placements were poisoned".into()))?
            .extend(items);
        Ok(())
    }

    pub(super) fn take_released(&self) -> Result<BTreeSet<String>> {
        Ok(std::mem::take(&mut *self.released.lock().map_err(
            |_| CoreError::Store("the released placements were poisoned".into()),
        )?))
    }

    fn unmoved(&self, item_id: &str, held: &Held) -> Result<bool> {
        let current = self
            .core
            .edges_from(item_id)?
            .into_iter()
            .filter(|edge| {
                edge.edge_type == PLACEMENT_EDGE && edge.to_id == self.folder && edge.version > 0
            })
            .min_by_key(rank_of);
        let at = current.as_ref().map(|edge| (edge.id.clone(), edge.version));
        Ok(at == held.at
            || matches!(
                (&current, &held.at, &held.from),
                (Some(edge), Some((id, _)), Some(from))
                    if edge.id == *id && path_of(edge).is_some_and(|at| same_path(at, from))
            ))
    }

    fn keep_refused(&self, refused: &Refused) -> Result<()> {
        let conn = self.core.conn()?;
        if refused.placements.is_empty() {
            store::meta_delete(&conn, META_REFUSED)
        } else {
            store::meta_set(&conn, META_REFUSED, &serde_json::to_string(refused)?)
        }
    }

    fn settings_version(&self) -> Result<Option<i64>> {
        store::held_version(&*self.core.conn()?, &self.folder)
    }

    fn refused(&self) -> Result<Option<Refused>> {
        let Some(json) = store::meta_get(&*self.core.conn()?, META_REFUSED)? else {
            return Ok(None);
        };
        let refused: Option<Refused> = serde_json::from_str(&json).ok();
        let settings = self.settings_version()?;
        let Some(mut refused) = refused else {
            store::meta_delete(&*self.core.conn()?, META_REFUSED)?;
            return Ok(None);
        };
        if Some(refused.settings) != settings {
            store::meta_delete(&*self.core.conn()?, META_REFUSED)?;
            self.release(refused.placements.into_keys())?;
            return Ok(None);
        }
        match (&refused.key, self.key_state()) {
            (Some(recorded), Ok(current)) if *recorded != current => {
                store::meta_delete(&*self.core.conn()?, META_REFUSED)?;
                self.release(refused.placements.into_keys())?;
                Ok(None)
            }
            (None, Ok(current)) => {
                refused.key = Some(current);
                self.keep_refused(&refused)?;
                Ok(Some(refused))
            }
            _ => Ok(Some(refused)),
        }
    }

    fn key_state(&self) -> Result<KeyState> {
        let mut last = self
            .key
            .lock()
            .map_err(|_| CoreError::Store("the key's record was poisoned".into()))?;
        if let Some(read) = last.as_ref()
            && crate::clock::now().saturating_duration_since(read.at) < KEY_REREAD
        {
            return read.state.clone().ok_or_else(|| {
                CoreError::Network("the key could not be read, and is asked again later".into())
            });
        }
        let asked = self
            .core
            .http()
            .and_then(|http| http.current_key())
            .map(|key| key.map(|key| KeyState::of(&key)).unwrap_or_default());
        *last = Some(KeyRead {
            state: asked.as_ref().ok().cloned(),
            at: crate::clock::now(),
        });
        asked
    }

    #[cfg(all(test, debug_assertions))]
    pub(super) fn age_key_read(&self, by: Duration) {
        if let Some(read) = self.key.lock().unwrap().as_mut() {
            read.at = read.at.checked_sub(by).expect("an instant that far back");
        }
    }

    pub(super) fn key_read_due(&self) -> Result<Option<Instant>> {
        if store::meta_get(&*self.core.conn()?, META_REFUSED)?.is_none() {
            return Ok(None);
        }
        let last = self
            .key
            .lock()
            .map_err(|_| CoreError::Store("the key's record was poisoned".into()))?;
        Ok(Some(last.as_ref().map_or_else(crate::clock::now, |read| {
            read.at + KEY_REREAD
        })))
    }

    pub(super) fn settle_placements(
        &self,
        report: &mut DrainReport,
        watched: bool,
    ) -> Result<(usize, HashSet<String>, bool)> {
        self.remember_refusals(report)?;
        if report.unavailable.is_some() || report.stopped.is_some() {
            return Ok((0, HashSet::new(), false));
        }
        let (gave_way, withdrawn, moved) = self.give_way(watched)?;
        report
            .verdicts
            .retain(|verdict| !withdrawn.contains(&verdict.id));
        Ok((gave_way, withdrawn, moved))
    }

    pub(super) fn remember_refusals(&self, report: &DrainReport) -> Result<()> {
        let mut refused: Vec<(String, Held)> = Vec::new();
        for verdict in &report.verdicts {
            let row = {
                let conn = self.core.conn()?;
                store::queued_write(&conn, &verdict.id)?
            };
            let Some(row) = row else {
                continue;
            };
            if gives_way(&row) || !places_by(&*self.core.conn()?, &self.folder, &row)? {
                continue;
            }
            if row.verdict == Some(Verdict::Refused)
                && row.answer.is_some()
                && let Some(item) = row.item_id.clone()
            {
                let path = asked_path(&store::payload_of(&*self.core.conn()?, &row.id)?)
                    .unwrap_or_default();
                let at = match row.kind {
                    WriteKind::UpdateEdge => row.edge_id.clone().zip(row.base_version),
                    _ => None,
                };
                let from = match &at {
                    Some((id, _)) => self
                        .core
                        .edges_from(&item)?
                        .into_iter()
                        .find(|edge| edge.id == *id)
                        .and_then(|edge| path_of(&edge).map(str::to_string))
                        .filter(|from| !same_path(from, &path)),
                    None => None,
                };
                refused.push((
                    item,
                    Held {
                        path,
                        at,
                        from,
                        hold: Hold::Refused,
                    },
                ));
            }
        }
        if !refused.is_empty() {
            self.remember_refused(refused)?;
        }
        Ok(())
    }

    fn give_way(&self, watched: bool) -> Result<(usize, HashSet<String>, bool)> {
        let queue = give_way_candidates(&*self.core.conn()?, &self.folder)?;
        let mut latest: Vec<QueuedWrite> = Vec::new();
        for row in queue {
            match latest.iter_mut().find(|held| held.edge_id == row.edge_id) {
                Some(held) => *held = row,
                None => latest.push(row),
            }
        }
        // Asked again each time, as a watch does not rest while any is held.
        self.unread()?
            .retain(|_, at| crate::clock::now().saturating_duration_since(*at) < GIVE_WAY_REREAD);
        let mut gave_way = 0;
        let mut withdrawn = HashSet::new();
        let mut moved = false;
        for row in latest {
            if watched && self.waits_to_be_read(&row.id)? {
                continue;
            }
            match self.take_servers_placement(&row) {
                Ok(Some((left, moves))) => {
                    gave_way += usize::from(!moves);
                    withdrawn.extend(left);
                    moved |= moves;
                }
                Ok(None) => {}
                Err(error) if !goes_on(&error) => return Err(error),
                Err(error) => {
                    if watched {
                        self.read_later(&row.id)?;
                    }
                    if error.is_environmental() {
                        break;
                    }
                }
            }
        }
        Ok((gave_way, withdrawn, moved))
    }

    fn unread(&self) -> Result<MutexGuard<'_, HashMap<String, Instant>>> {
        self.unread_give_ways
            .lock()
            .map_err(|_| CoreError::Store("the give-way record was poisoned".into()))
    }

    pub(super) fn waits_to_be_read(&self, write: &str) -> Result<bool> {
        Ok(self.unread()?.contains_key(write))
    }

    pub(super) fn read_later(&self, write: &str) -> Result<()> {
        self.unread()?.insert(write.into(), crate::clock::now());
        Ok(())
    }

    fn take_servers_placement(
        &self,
        answered: &QueuedWrite,
    ) -> Result<Option<(Vec<String>, bool)>> {
        let (Some(source), Some(edge_id)) =
            (answered.item_id.as_deref(), answered.edge_id.as_deref())
        else {
            return Ok(None);
        };
        // Read before the transaction: reading the key can ask the server.
        let due = state::bound_to_item(&*self.core.conn()?, source)?
            .is_some_and(|bound| bound.bases.placement_due);
        let mut refusals = due.then(|| self.refusal_record()).transpose()?;
        let through = (answered.kind != WriteKind::CreateEdge).then_some(answered.id.as_str());
        let _late = self.core.late_edges()?;
        let (context, known) = {
            let conn = self.core.conn()?;
            let context = crate::reach::Context::capture(&conn)?;
            let mut known = Vec::new();
            for edge in store::edges_from(&conn, source)? {
                if edge.edge_type == PLACEMENT_EDGE && edge.to_id == self.folder {
                    let before = store::stamp(&conn, Subject::Edge, &edge.id)?;
                    known.push((edge.id, before));
                }
            }
            (context, known)
        };
        let http = context.http(self.core.http()?);
        let read = |id: String, held: Option<crate::wire::WireEdge>, before| ReadBack::Edge {
            context: context.clone(),
            id,
            held: held.map(Box::new),
            before,
            absent: false,
        };
        #[cfg(debug_assertions)]
        crate::fault::hold(|| "folder-give-way-read");
        let result = (|| {
            let mut reads = Vec::new();
            let mut cursor: Option<String> = None;
            let mut seen = std::collections::HashSet::new();
            loop {
                let page = http.item_edges_page(source, PLACEMENT_EDGE, cursor.as_deref())?;
                for edge in page.data {
                    if edge.to_id == self.folder {
                        reads.push(read(edge.id.clone(), Some(edge), None));
                    }
                }
                match page.next_cursor {
                    Some(next) if seen.insert(next.clone()) => cursor = Some(next),
                    Some(_) => return Err(crate::reach::invalid()),
                    None => break,
                }
            }
            for (id, before) in known {
                let listed = reads
                    .iter()
                    .any(|read| matches!(read, ReadBack::Edge { id: found, .. } if *found == id));
                if !listed {
                    let current = http.edge(&id)?;
                    reads.push(read(id, current, before));
                }
            }
            let mut conn = self.core.conn()?;
            let tx = conn.transaction()?;
            context.check(&tx)?;
            if !store::queued_write(&tx, &answered.id)?.is_some_and(|row| gives_way(&row)) {
                return Ok(None);
            }
            let asked = store::payload_of(&tx, &answered.id)?;
            let withdrawn = store::withdraw_edge_writes(&tx, edge_id, through)?;
            #[cfg(debug_assertions)]
            crate::fault::hold(|| "folder-give-way-withdrawn");
            for read in &reads {
                crate::drain::apply_read_back(&tx, read)?;
            }
            let moved = match refusals.as_mut() {
                Some(record) => {
                    self.refuse_due_copy(&tx, source, record)?;
                    false
                }
                None => made_with_its_item(answered) && self.place_saved(&tx, source, &asked)?,
            };
            tx.commit()?;
            Ok(Some((withdrawn, moved)))
        })();
        result.map_err(|error| {
            context
                .failed(&self.core, error)
                .unwrap_or_else(|error| error)
        })
    }

    // folder-files/placement-saved-wins
    fn place_saved(&self, tx: &rusqlite::Connection, item_id: &str, asked: &str) -> Result<bool> {
        let never_moved = self
            .placement_in(tx, item_id)?
            .is_some_and(|edge| edge.version == 1);
        let Some(bound) = state::bound_to_item(tx, item_id)?.filter(|_| never_moved) else {
            return Ok(false);
        };
        let form = serde_json::from_str::<Value>(asked)?
            .pointer("/properties/form")
            .cloned();
        self.place_in(tx, item_id, &bound.path, form, &Withheld::new())
    }

    #[cfg(all(test, debug_assertions))]
    pub(super) fn withhold(&self, item_id: &str, path: &str) -> Result<()> {
        self.remember_refused(vec![(
            item_id.to_string(),
            Held {
                path: path.to_string(),
                at: None,
                from: None,
                hold: Hold::Refused,
            },
        )])
    }

    fn refusal_record(&self) -> Result<Refused> {
        Ok(match self.refused()? {
            Some(record) => record,
            None => Refused {
                key: self.key_state().ok(),
                settings: self.settings_version()?.unwrap_or(0),
                placements: Withheld::new(),
            },
        })
    }

    // folder-files/unproven-copy-placed-newer: in the give-way's transaction, so the file is never left to the server's placement.
    fn refuse_due_copy(
        &self,
        tx: &rusqlite::Connection,
        copy: &str,
        record: &mut Refused,
    ) -> Result<()> {
        let Some(mut bound) = state::bound_to_item(tx, copy)? else {
            return Ok(());
        };
        if !bound.bases.placement_due {
            return Ok(());
        }
        bound.bases.placement_due = false;
        state::bind(tx, &bound)?;
        let current = store::edges_from(tx, copy)?
            .into_iter()
            .filter(|edge| {
                edge.edge_type == PLACEMENT_EDGE && edge.to_id == self.folder && edge.version > 0
            })
            .min_by_key(rank_of);
        let Some(edge) = current else {
            return Ok(());
        };
        let Some(from) = path_of(&edge).filter(|from| !same_path(from, &bound.path)) else {
            return Ok(());
        };
        record.placements.insert(
            copy.to_string(),
            Held {
                path: bound.path,
                at: Some((edge.id.clone(), edge.version)),
                from: Some(from.to_string()),
                hold: Hold::Refused,
            },
        );
        store::meta_set(tx, META_REFUSED, &serde_json::to_string(record)?)
    }

    fn remember_refused(&self, placements: Vec<(String, Held)>) -> Result<()> {
        let mut record = self.refusal_record()?;
        for (item, held) in placements {
            // A refused write that names no path, such as a form, keeps the refused move before it.
            if held.path.is_empty() && record.placements.contains_key(&item) {
                continue;
            }
            record.placements.insert(item, held);
        }
        self.keep_refused(&record)
    }
}

fn give_way_candidates(conn: &rusqlite::Connection, folder: &str) -> Result<Vec<QueuedWrite>> {
    let answered = store::read_writes(
        conn,
        "WHERE (kind = ?1 AND verdict = ?2) OR (verdict = ?3 AND reason = ?4)",
        [
            WriteKind::CreateEdge.as_str(),
            Verdict::Refused.as_str(),
            Verdict::Blocked.as_str(),
            BlockedReason::ConflictUnresolved.as_str(),
        ],
    )?;
    let mut placing = Vec::new();
    for row in answered {
        if gives_way(&row) && places_by(conn, folder, &row)? {
            placing.push(row);
        }
    }
    Ok(placing)
}

fn places_by(conn: &rusqlite::Connection, folder: &str, row: &QueuedWrite) -> Result<bool> {
    if row.to_id.as_deref() != Some(folder) {
        return Ok(false);
    }
    let edge_type = match row.kind {
        WriteKind::CreateEdge => serde_json::from_str::<Value>(&store::payload_of(conn, &row.id)?)
            .ok()
            .and_then(|body| {
                body.get("edge_type")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            }),
        WriteKind::UpdateEdge => match row.edge_id.as_deref() {
            Some(id) => store::edge_ends(conn, id)?.map(|edge| edge.edge_type),
            None => None,
        },
        _ => None,
    };
    Ok(edge_type.as_deref() == Some(PLACEMENT_EDGE))
}

fn gives_way(row: &QueuedWrite) -> bool {
    let duplicate = row.verdict == Some(Verdict::Refused)
        && row.kind == WriteKind::CreateEdge
        && row.answer.as_deref().is_some_and(is_duplicate);
    duplicate || row.blocked_reason() == Some(BlockedReason::ConflictUnresolved)
}

// A pull places only items the server holds, so a placement that waits on its item's create is of a file saved here.
fn made_with_its_item(row: &QueuedWrite) -> bool {
    row.kind == WriteKind::CreateEdge && !row.depends_on.is_empty()
}

fn saved_here(conn: &rusqlite::Connection, edge_id: &str) -> Result<bool> {
    let creates = store::read_writes(
        conn,
        "WHERE edge_id = ?1 AND kind = ?2",
        [edge_id, WriteKind::CreateEdge.as_str()],
    )?;
    Ok(creates.iter().any(made_with_its_item))
}

pub(super) fn goes_on(error: &CoreError) -> bool {
    match error {
        CoreError::RenewalFailed(_) | CoreError::StorageFull(_) => false,
        CoreError::NotFound { .. }
        | CoreError::Forbidden { .. }
        | CoreError::Unauthorized { .. }
        | CoreError::Validation { .. }
        | CoreError::Decoding(_) => true,
        CoreError::Server { status, .. } if (400..500).contains(status) => true,
        _ => error.is_environmental(),
    }
}

pub(super) fn rank_of(edge: &Edge) -> Rank {
    let (unread, instant, text) = made(&edge.created_at);
    (false, false, unread, instant, text, edge.id.clone())
}

// folder-files/placement-collision-order
pub(super) fn claim_of(edge: &Edge, item: &Item) -> Rank {
    let restored = item.restored_at.as_ref().unwrap_or(&edge.created_at);
    let (unread, instant, text) = made(restored).max(made(&edge.created_at));
    (false, false, unread, instant, text, edge.id.clone())
}

pub(super) fn unplaced_rank(settled: bool) -> Rank {
    (
        true,
        !settled,
        false,
        i64::MIN,
        String::new(),
        String::new(),
    )
}

pub(super) fn unplaced_claim(settled: bool, item: &Item) -> Rank {
    let (unread, instant, text) = made(&item.created_at);
    (true, !settled, unread, instant, text, item.id.clone())
}

fn made(created_at: &str) -> (bool, i64, String) {
    match marfa_rules::time::epoch_ms(created_at) {
        Some(instant) => (false, instant, String::new()),
        None => (true, 0, created_at.to_owned()),
    }
}

pub(crate) fn is_duplicate(answer: &str) -> bool {
    serde_json::from_str::<Value>(answer).is_ok_and(|body| {
        body.pointer("/error/details/constraint")
            .and_then(Value::as_str)
            == Some("duplicate")
    })
}

pub(super) fn places(key: &Value) -> bool {
    matches!(grant(key).as_deref(), Some("write"))
}

pub(crate) fn reads(key: &Value, item_type: &str) -> bool {
    matches!(
        resolved(key, "type_permissions", item_type).as_deref(),
        Some("read" | "write")
    )
}

fn grant(key: &Value) -> Option<String> {
    resolved(key, "edge_permissions", PLACEMENT_EDGE)
}

fn resolved(key: &Value, map: &str, name: &str) -> Option<String> {
    let grants = key.get(map).and_then(Value::as_object)?;
    let resolved = grants.get(name).or_else(|| {
        grants
            .iter()
            .filter_map(|(pattern, level)| {
                let root = pattern.strip_suffix(".*")?;
                (name == root || name.starts_with(&format!("{root}.")))
                    .then_some((root.len(), level))
            })
            .max_by_key(|(length, _)| *length)
            .map(|(_, level)| level)
            .or_else(|| grants.get("*"))
    });
    resolved.and_then(Value::as_str).map(str::to_string)
}

pub(super) fn path_of(edge: &Edge) -> Option<&str> {
    edge.properties.get(PATH_PROPERTY).and_then(Value::as_str)
}

pub(super) fn placed_path(edge: Option<&Edge>) -> Option<String> {
    edge.and_then(path_of).and_then(cleaned)
}

pub(super) fn cleaned(path: &str) -> Option<String> {
    let names: Vec<&str> = path
        .split('/')
        .filter(|name| !name.is_empty() && *name != ".")
        .collect();
    if names.is_empty() || names.contains(&"..") {
        return None;
    }
    Some(names.join("/"))
}

// As the pull claims paths: `./Note.md`, `Note.md/` and `Note.md` are one path.
pub(super) fn same_path(one: &str, other: &str) -> bool {
    matches!((cleaned(one), cleaned(other)), (Some(one), Some(other)) if marfa_rules::names::same(&one, &other))
}

pub(super) const NUMBERS_TRIED: u64 = 10_000;

fn numbered(path: &str, number: u64) -> String {
    let (dir, name) = match path.rsplit_once('/') {
        Some((dir, name)) => (format!("{dir}/"), name),
        None => (String::new(), path),
    };
    let (stem, extension) = super::names::split_extension(name);
    let (stem, _) = super::names::unnumbered(stem);
    let name = super::names::fitted(stem, &format!(" ({number}){extension}"));
    format!("{dir}{name}")
}

pub(super) fn beside(path: &str, taken: impl Fn(&str) -> bool) -> Option<String> {
    (2..2 + NUMBERS_TRIED)
        .map(|number| numbered(path, number))
        .find(|candidate| !taken(candidate))
}

pub(super) fn is_beside(path: &str, of: &str) -> bool {
    let (stem, _) = super::names::split_extension(marfa_rules::names::name_of(path));
    super::names::unnumbered(stem)
        .1
        .and_then(|digits| digits.parse().ok())
        .filter(|number| *number >= 2)
        .is_some_and(|number| !same_path(path, of) && same_path(path, &numbered(of, number)))
}

pub(super) fn suited(item: &Item, path: &str, catalog: &Catalog) -> bool {
    match super::bytes_of(item, catalog) {
        None => super::is_document(Path::new(path)),
        Some(_) => {
            let named = crate::blob::mime_type_for(Path::new(path), None);
            named == UNNAMED_MIME
                || item
                    .properties
                    .get("mime_type")
                    .and_then(Value::as_str)
                    .is_none_or(|own| own == named)
        }
    }
}

const UNNAMED_MIME: &str = "application/octet-stream";

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_path_beside_takes_the_first_free_number_from_the_bare_name() {
        let taken = ["Shared (2).md", "Shared (3).md"];
        let free = |candidate: &str| taken.contains(&candidate);
        assert_eq!(beside("Shared.md", free).as_deref(), Some("Shared (4).md"));
        assert_eq!(
            beside("Shared (2).md", free).as_deref(),
            Some("Shared (4).md")
        );
        assert_eq!(
            beside("a/Plan (x).md", |_| false).as_deref(),
            Some("a/Plan (x) (2).md")
        );
        assert_eq!(beside("README", |_| false).as_deref(), Some("README (2)"));
        let cut = format!("{}.md", "\u{65e5}".repeat(84));
        let numbered = beside(&format!("a/{cut}"), |_| false);
        assert_eq!(
            numbered,
            Some(format!("a/{} (2).md", "\u{65e5}".repeat(82)))
        );
        let long = format!("{}.md", "x".repeat(252));
        let taken = [format!("{} (2).md", "x".repeat(248))];
        assert_eq!(
            beside(&long, |candidate| taken
                .iter()
                .any(|held| held == candidate)),
            Some(format!("{} (3).md", "x".repeat(248)))
        );
    }

    #[test]
    fn a_path_beside_finds_a_free_number_past_thousands_of_copies() {
        let copies: HashSet<String> = (2..3000).map(|n| format!("Note ({n}).md")).collect();
        assert_eq!(
            beside("Note.md", |candidate| copies.contains(candidate)).as_deref(),
            Some("Note (3000).md")
        );
    }

    #[test]
    fn a_path_beside_is_none_when_every_number_is_taken() {
        let asked = std::cell::Cell::new(0);
        let every = |_: &str| {
            asked.set(asked.get() + 1);
            true
        };
        assert_eq!(beside("Note.md", every), None);
        assert_eq!(asked.get(), NUMBERS_TRIED);
    }

    #[test]
    fn only_a_name_made_beside_a_path_is_one() {
        let long = format!("{}.png", "x".repeat(251));
        let cut = beside(&long, |_| false).unwrap();
        for (path, of) in [
            ("Trips/image (2).png", "Trips/image.png"),
            ("Trips/Image (12).PNG", "Trips/image.png"),
            ("image (3).png", "image (2).png"),
            ("README (2)", "README"),
            (cut.as_str(), long.as_str()),
        ] {
            assert!(is_beside(path, of), "{path} beside {of}");
        }
        for (path, of) in [
            ("image.png", "image.png"),
            ("image (2).png", "image (2).png"),
            ("image.png", "image (2).png"),
            ("image (1).png", "image.png"),
            ("image (02).png", "image.png"),
            ("image (old).png", "image.png"),
            ("image (2).jpg", "image.png"),
            ("image2 (2).png", "image.png"),
            ("Trips/image (2).png", "Work/image.png"),
            ("Trips/image (2).png", "image.png"),
        ] {
            assert!(!is_beside(path, of), "{path} beside {of}");
        }
    }

    fn moved_and_refused_as_stale(url: String) -> (tempfile::TempDir, Folder) {
        moved_and_blocked(url, BlockedReason::ConflictUnresolved, "Second/Plan.md")
    }

    fn moved_and_blocked(
        url: String,
        reason: BlockedReason,
        to: &str,
    ) -> (tempfile::TempDir, Folder) {
        let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let db = dir.path().join(super::super::STATE_DIR).join("core.sqlite");
        std::fs::create_dir_all(db.parent().unwrap()).unwrap();
        let core = super::super::working(crate::Core::open(&db, None).unwrap()).unwrap();
        super::super::settings_file::bind(&core, "folder").unwrap();
        {
            let conn = core.conn().unwrap();
            store::meta_set(&conn, store::META_EVENT_CURSOR, "10").unwrap();
            store::meta_set(&conn, crate::reach::FENCE, crate::scripted::FENCE).unwrap();
            store::meta_set(&conn, store::META_INSTANCE_ID, crate::scripted::INSTANCE).unwrap();
            store::meta_set(&conn, store::META_SLICE_TYPES, "[\"core.note\"]").unwrap();
            store::meta_set(&conn, store::META_SLICE_TIER, "library").unwrap();
            store::replace_types(
                &conn,
                &[store::testing::wire_type("core.note", None, Some("title"))],
            )
            .unwrap();
            let note = store::testing::note("note", "Plan", "", "2026-01-01T00:00:00Z");
            store::put_server_item(&conn, &note, None, &marfa_rules::catalog::Catalog::empty())
                .unwrap();
            store::put_server_edge(&conn, &placed_at(1, "Plan.md")).unwrap();
        }
        core.update_edge(
            "placed",
            &EdgeEdit {
                properties: json!({ "path": to }).as_object().unwrap().clone(),
                base_version: Some(1),
                ..Default::default()
            },
        )
        .unwrap();
        store::block_unanswered(&core.conn().unwrap(), reason).unwrap();
        drop(core);
        let folder = Folder::open(
            dir.path(),
            Some(crate::Server {
                url,
                key: "fixture".into(),
            }),
        )
        .unwrap();
        (dir, folder)
    }

    fn blocked(folder: &Folder) -> QueuedWrite {
        store::queued_writes(&folder.core.conn().unwrap())
            .unwrap()
            .into_iter()
            .find(|row| row.edge_id.as_deref() == Some("placed"))
            .unwrap()
    }

    fn placed_at(version: i64, path: &str) -> crate::wire::WireEdge {
        let mut edge = store::testing::wire_edge("placed", "note", "folder", PLACEMENT_EDGE);
        edge.properties.insert("path".into(), path.into());
        edge.version = version;
        edge.updated_at = format!("2026-01-0{version}T00:00:00Z");
        edge
    }

    fn made_at(id: &str, created_at: &str) -> Item {
        let mut wire = store::testing::note(id, "Plan", "", "2026-01-01T00:00:00.000Z");
        wire.created_at = created_at.into();
        Item::from_wire(wire, Vec::new()).unwrap()
    }

    fn first_to_claim(items: &[Item]) -> &str {
        items
            .iter()
            .min_by_key(|item| unplaced_claim(true, item))
            .map(|item| item.id.as_str())
            .unwrap()
    }

    #[test]
    fn an_item_made_earlier_in_another_zone_keeps_the_plain_name() {
        let earlier = "2026-01-01T10:00:00+05:00";
        let later = "2026-01-01T06:00:00.000Z";
        assert!(earlier > later);
        assert_eq!(
            first_to_claim(&[made_at("a-later", later), made_at("b-earlier", earlier)]),
            "b-earlier"
        );
        let edge = |id: &str, created_at: &str| {
            rank_of(&Edge {
                id: id.into(),
                from_id: "note".into(),
                to_id: "folder".into(),
                edge_type: PLACEMENT_EDGE.into(),
                properties: Map::new(),
                version: 1,
                created_at: created_at.into(),
                updated_at: created_at.into(),
            })
        };
        assert!(edge("b-earlier", earlier) < edge("a-later", later));
    }

    #[test]
    fn one_instant_written_two_ways_is_decided_by_id() {
        let zulu = "2026-01-01T05:00:00.000Z";
        let offset = "2026-01-01T06:00:00+01:00";
        assert_eq!(
            first_to_claim(&[made_at("a", offset), made_at("b", zulu)]),
            "a"
        );
        assert_eq!(
            first_to_claim(&[made_at("b", offset), made_at("a", zulu)]),
            "a"
        );
    }

    #[test]
    fn a_made_time_that_does_not_read_ranks_after_every_one_that_does() {
        for unreadable in ["", "0000", "not a time"] {
            assert_eq!(
                first_to_claim(&[
                    made_at("a", unreadable),
                    made_at("b", "9999-12-31T23:59:59.999Z"),
                ]),
                "b"
            );
        }
    }

    fn placed_json(version: i64, path: &str) -> Value {
        edge_json(placed_at(version, path))
    }

    fn edge_json(edge: crate::wire::WireEdge) -> Value {
        json!({
            "id": edge.id,
            "from_id": edge.from_id,
            "to_id": edge.to_id,
            "edge_type": edge.edge_type,
            "properties": edge.properties,
            "version": edge.version,
            "created_at": edge.created_at,
            "updated_at": edge.updated_at,
        })
    }

    #[test]
    fn giving_way_keeps_a_placement_that_arrives_while_the_server_is_read() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let server = crate::scripted::Scripted::start();
        let ready = Arc::new(AtomicBool::new(false));
        let listing = "/items/note/edges";
        server.on(
            listing,
            vec![crate::scripted::Answer::WaitFor {
                ready: Arc::clone(&ready),
                answer: Box::new(crate::scripted::certified(crate::scripted::json(
                    200,
                    &json!({ "data": [placed_json(2, "First/Plan.md")], "next_cursor": null })
                        .to_string(),
                ))),
            }],
        );
        let (_dir, folder) = moved_and_refused_as_stale(server.url());
        std::thread::scope(|scope| {
            let giving_way = scope.spawn(|| folder.take_servers_placement(&blocked(&folder)));
            server.wait_for(listing, 1, Duration::from_secs(10));
            {
                let mut conn = folder.core.conn().unwrap();
                let tx = conn.transaction().unwrap();
                store::put_server_edge(&tx, &placed_at(3, "Third/Plan.md")).unwrap();
                store::lay_waiting_edge_writes_over(&tx, "placed").unwrap();
                tx.commit().unwrap();
            }
            ready.store(true, Ordering::SeqCst);
            assert!(giving_way.join().unwrap().unwrap().is_some());
        });
        let conn = folder.core.conn().unwrap();
        let held = store::edge_by_id(&conn, "placed").unwrap().unwrap();
        assert_eq!(
            (held.version, path_of(&held)),
            (3, Some("Third/Plan.md")),
            "giving way left the copy showing something other than the newest placement"
        );
        assert!(
            store::queued_writes(&conn)
                .unwrap()
                .iter()
                .all(|row| row.edge_id.as_deref() != Some("placed")),
            "the stale move was not withdrawn"
        );
    }

    #[test]
    fn giving_way_forgets_an_edge_the_server_no_longer_holds_unless_the_copy_moved_it_since() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let other = |version: i64| {
            let mut edge = placed_at(version, "Other.md");
            edge.id = "other".into();
            edge
        };
        for moved_meanwhile in [false, true] {
            let server = crate::scripted::Scripted::start();
            let ready = Arc::new(AtomicBool::new(false));
            server.on(
                "/items/note/edges",
                vec![crate::scripted::certified(crate::scripted::json(
                    200,
                    &json!({ "data": [placed_json(2, "First/Plan.md")], "next_cursor": null })
                        .to_string(),
                ))],
            );
            server.on(
                "/edges/other",
                vec![crate::scripted::Answer::WaitFor {
                    ready: Arc::clone(&ready),
                    answer: Box::new(crate::scripted::certified(crate::scripted::refusal(
                        404,
                        "edge_not_found",
                    ))),
                }],
            );
            let (_dir, folder) = moved_and_refused_as_stale(server.url());
            store::put_server_edge(&folder.core.conn().unwrap(), &other(1)).unwrap();
            std::thread::scope(|scope| {
                let giving_way = scope.spawn(|| folder.take_servers_placement(&blocked(&folder)));
                server.wait_for("/edges/other", 1, Duration::from_secs(10));
                if moved_meanwhile {
                    store::put_server_edge(&folder.core.conn().unwrap(), &other(2)).unwrap();
                }
                ready.store(true, Ordering::SeqCst);
                assert!(giving_way.join().unwrap().unwrap().is_some());
            });
            let held = store::edge_by_id(&folder.core.conn().unwrap(), "other").unwrap();
            assert_eq!(
                held.map(|edge| edge.version),
                moved_meanwhile.then_some(2),
                "moved meanwhile: {moved_meanwhile}"
            );
        }
    }

    fn drained(verdicts: Vec<crate::drain::DrainVerdict>) -> DrainReport {
        DrainReport {
            answered: verdicts.len(),
            held: 0,
            undelivered: 0,
            unsent: 0,
            unmade: 0,
            unavailable: None,
            limited: false,
            verdicts,
            stopped: None,
            refused_by: None,
            unclaimed_sources: Vec::new(),
            retry_after_seconds: None,
        }
    }

    fn reported(folder: &Folder) -> Vec<crate::drain::DrainVerdict> {
        store::queued_writes(&folder.core.conn().unwrap())
            .unwrap()
            .into_iter()
            .filter(|row| row.edge_id.as_deref() == Some("placed"))
            .map(|row| crate::drain::DrainVerdict {
                id: row.id,
                kind: row.kind,
                item_id: row.item_id,
                edge_id: row.edge_id,
                verdict: row.verdict,
                reason: row.reason,
                refusal: None,
                conflicted_copy_id: None,
                refusals: row.refusals,
                replayed: false,
                merged_fields: Vec::new(),
                conflicts: Vec::new(),
            })
            .collect()
    }

    fn held_path(folder: &Folder) -> Option<String> {
        let held = store::edge_by_id(&folder.core.conn().unwrap(), "placed").unwrap()?;
        path_of(&held).map(str::to_string)
    }

    fn placements_listed(version: i64, path: &str) -> crate::scripted::Answer {
        crate::scripted::certified(crate::scripted::json(
            200,
            &json!({ "data": [placed_json(version, path)], "next_cursor": null }).to_string(),
        ))
    }

    #[test]
    fn a_give_way_whose_read_failed_is_finished_by_a_later_drain() {
        let server = crate::scripted::Scripted::start();
        server.on(
            "/items/note/edges",
            vec![
                crate::scripted::refusal(503, "unavailable"),
                placements_listed(2, "First/Plan.md"),
            ],
        );
        let (_dir, folder) = moved_and_refused_as_stale(server.url());
        let _ = folder.settle_placements(&mut drained(reported(&folder)), false);
        let gave_way = folder
            .settle_placements(&mut drained(Vec::new()), false)
            .unwrap()
            .0;
        assert_eq!(gave_way, 1, "a later drain did not finish giving way");
        assert_eq!(held_path(&folder).as_deref(), Some("First/Plan.md"));
        assert!(
            store::queued_writes(&folder.core.conn().unwrap())
                .unwrap()
                .is_empty(),
            "the stale move stayed queued"
        );
    }

    #[test]
    fn a_give_way_read_that_fails_keeps_the_write_the_copy_and_the_report() {
        let refusals = [
            (503, "unavailable"),
            (404, "item_not_found"),
            (403, "type_not_permitted"),
        ];
        for (status, code) in refusals {
            let server = crate::scripted::Scripted::start();
            let refused = || match status {
                503 => crate::scripted::refusal(status, code),
                _ => crate::scripted::certified(crate::scripted::refusal(status, code)),
            };
            server.on(
                "/items/note/edges",
                vec![refused(), refused(), placements_listed(2, "First/Plan.md")],
            );
            let (_dir, folder) = moved_and_refused_as_stale(server.url());
            let before = blocked(&folder);
            for (drain, watched, reads) in [(0, true, 1), (1, true, 1), (2, false, 2)] {
                let mut report = drained(reported(&folder));
                let gave_way = folder
                    .settle_placements(&mut report, watched)
                    .unwrap_or_else(|error| {
                        panic!("{status} failed drain {drain}: {error}");
                    })
                    .0;
                assert_eq!(gave_way, 0, "{status}");
                assert_eq!(
                    report.verdicts.iter().map(|v| &v.id).collect::<Vec<_>>(),
                    vec![&before.id],
                    "{status}: drain {drain} lost its verdict"
                );
                assert_eq!(blocked(&folder), before, "{status}");
                assert_eq!(held_path(&folder).as_deref(), Some("Second/Plan.md"));
                assert_eq!(
                    server.seen("/items/note/edges").len(),
                    reads,
                    "{status}: drain {drain} read the placement again within the minute of a watch, or a drain outside one did not"
                );
            }
            // The witness: the read answered, it gives way.
            assert_eq!(
                folder
                    .settle_placements(&mut drained(Vec::new()), false)
                    .unwrap()
                    .0,
                1
            );
            assert_eq!(held_path(&folder).as_deref(), Some("First/Plan.md"));
        }
    }

    fn memo_moved_and_refused_as_stale(folder: &Folder) {
        {
            let conn = folder.core.conn().unwrap();
            let memo = store::testing::note("memo", "Memo", "", "2026-01-01T00:00:00Z");
            store::put_server_item(&conn, &memo, None, &marfa_rules::catalog::Catalog::empty())
                .unwrap();
            store::put_server_edge(&conn, &memo_at(1, "Memo.md")).unwrap();
        }
        folder
            .core
            .update_edge(
                "memo-placed",
                &EdgeEdit {
                    properties: json!({ "path": "Elsewhere/Memo.md" })
                        .as_object()
                        .unwrap()
                        .clone(),
                    base_version: Some(1),
                    ..Default::default()
                },
            )
            .unwrap();
        store::block_unanswered(
            &folder.core.conn().unwrap(),
            BlockedReason::ConflictUnresolved,
        )
        .unwrap();
    }

    fn memo_at(version: i64, path: &str) -> crate::wire::WireEdge {
        let mut edge = placed_at(version, path);
        edge.id = "memo-placed".into();
        edge.from_id = "memo".into();
        edge
    }

    #[test]
    fn an_environmental_give_way_failure_leaves_the_other_edges_to_the_next_drain() {
        let server = crate::scripted::Scripted::start();
        server.on(
            "/items/note/edges",
            vec![
                crate::scripted::refusal(503, "unavailable"),
                placements_listed(2, "First/Plan.md"),
            ],
        );
        server.on(
            "/items/memo/edges",
            vec![crate::scripted::certified(crate::scripted::json(
                200,
                &json!({ "data": [edge_json(memo_at(2, "Kept/Memo.md"))], "next_cursor": null })
                    .to_string(),
            ))],
        );
        let (_dir, folder) = moved_and_refused_as_stale(server.url());
        memo_moved_and_refused_as_stale(&folder);
        let gave_way = folder
            .settle_placements(&mut drained(Vec::new()), false)
            .unwrap()
            .0;
        assert_eq!(gave_way, 0);
        assert!(
            server.seen("/items/memo/edges").is_empty(),
            "a drain went on reading a server that had just failed"
        );
        // The witness: the next drain reads for both and gives way twice.
        let gave_way = folder
            .settle_placements(&mut drained(Vec::new()), false)
            .unwrap()
            .0;
        assert_eq!(gave_way, 2);
        assert_eq!(server.seen("/items/memo/edges").len(), 1);
        let memo = store::edge_by_id(&folder.core.conn().unwrap(), "memo-placed")
            .unwrap()
            .unwrap();
        assert_eq!(path_of(&memo), Some("Kept/Memo.md"));
    }

    #[test]
    fn a_give_way_read_that_finds_another_server_ends_the_drain() {
        let server = crate::scripted::Scripted::start();
        server.on(
            "/items/note/edges",
            vec![placements_listed(2, "First/Plan.md")],
        );
        let (dir, folder) = moved_and_refused_as_stale(server.url());
        store::meta_set(
            &folder.core.conn().unwrap(),
            store::META_SERVER_ORIGIN,
            "http://127.0.0.1:8",
        )
        .unwrap();
        drop(folder);
        server.on(
            "/",
            vec![crate::scripted::root(
                "00000000-0000-7000-8000-000000000001",
            )],
        );
        let folder = Folder::open(
            dir.path(),
            Some(crate::Server {
                url: server.url(),
                key: "fixture".into(),
            }),
        )
        .unwrap();
        let before = blocked(&folder);
        let ended = folder.settle_placements(&mut drained(reported(&folder)), false);
        assert!(
            matches!(ended, Err(CoreError::WrongServer { .. })),
            "{ended:?}"
        );
        assert_eq!(blocked(&folder), before);
        assert!(server.seen("/items/note/edges").is_empty());
    }

    #[test]
    fn a_drain_that_found_the_server_unable_to_answer_reads_nothing_to_give_way() {
        let server = crate::scripted::Scripted::start();
        server.on(
            "/items/note/edges",
            vec![placements_listed(2, "First/Plan.md")],
        );
        let (_dir, folder) = moved_and_refused_as_stale(server.url());
        let before = blocked(&folder);
        for (unavailable, stopped) in [(true, false), (false, true)] {
            let mut report = DrainReport {
                unavailable: unavailable.then(|| "the server did not answer".into()),
                stopped: stopped.then(|| "credential_refused".into()),
                ..drained(reported(&folder))
            };
            assert_eq!(folder.settle_placements(&mut report, false).unwrap().0, 0);
            assert!(server.seen("/items/note/edges").is_empty());
            assert_eq!(blocked(&folder), before);
            assert_eq!(report.verdicts.len(), 1);
        }
        // The witness: a drain that reached the server gives way.
        assert_eq!(
            folder
                .settle_placements(&mut drained(Vec::new()), false)
                .unwrap()
                .0,
            1
        );
    }

    #[test]
    fn giving_way_keeps_a_move_queued_after_the_one_the_server_answered() {
        let server = crate::scripted::Scripted::start();
        server.on(
            "/items/note/edges",
            vec![placements_listed(2, "First/Plan.md")],
        );
        let (_dir, folder) = moved_and_refused_as_stale(server.url());
        let stale = blocked(&folder);
        {
            let conn = folder.core.conn().unwrap();
            store::put_server_edge(&conn, &placed_at(2, "First/Plan.md")).unwrap();
            store::lay_waiting_edge_writes_over(&conn, "placed").unwrap();
        }
        folder
            .core
            .update_edge(
                "placed",
                &EdgeEdit {
                    properties: json!({ "path": "Third/Plan.md" })
                        .as_object()
                        .unwrap()
                        .clone(),
                    base_version: Some(2),
                    ..Default::default()
                },
            )
            .unwrap();
        let queued = store::queued_writes(&folder.core.conn().unwrap()).unwrap();
        assert_eq!(queued.len(), 2, "the later move was not queued on its own");
        let later = queued.last().unwrap().clone();
        let mut report = drained(reported(&folder));
        assert_eq!(folder.settle_placements(&mut report, false).unwrap().0, 1);
        assert_eq!(
            store::queued_writes(&folder.core.conn().unwrap()).unwrap(),
            vec![later.clone()],
            "giving way took a move queued after the one the server answered"
        );
        assert_eq!(
            report.verdicts.iter().map(|v| &v.id).collect::<Vec<_>>(),
            vec![&later.id],
            "the withdrawn move is still reported, or the later one is not"
        );
        assert_ne!(stale.id, later.id);
        let held = store::edge_by_id(&folder.core.conn().unwrap(), "placed")
            .unwrap()
            .unwrap();
        assert_eq!((held.version, path_of(&held)), (2, Some("Third/Plan.md")));
    }

    #[test]
    fn giving_way_from_two_stale_moves_of_one_edge_reads_once_and_takes_both() {
        let server = crate::scripted::Scripted::start();
        server.on(
            "/items/note/edges",
            vec![placements_listed(2, "First/Plan.md")],
        );
        let (_dir, folder) = moved_and_refused_as_stale(server.url());
        folder
            .core
            .update_edge(
                "placed",
                &EdgeEdit {
                    properties: json!({ "path": "Third/Plan.md" })
                        .as_object()
                        .unwrap()
                        .clone(),
                    base_version: Some(1),
                    ..Default::default()
                },
            )
            .unwrap();
        store::block_unanswered(
            &folder.core.conn().unwrap(),
            BlockedReason::ConflictUnresolved,
        )
        .unwrap();
        assert_eq!(reported(&folder).len(), 2);
        let mut report = drained(reported(&folder));
        assert_eq!(folder.settle_placements(&mut report, false).unwrap().0, 1);
        assert_eq!(server.seen("/items/note/edges").len(), 1);
        assert!(report.verdicts.is_empty());
        assert!(
            store::queued_writes(&folder.core.conn().unwrap())
                .unwrap()
                .is_empty()
        );
        assert_eq!(held_path(&folder).as_deref(), Some("First/Plan.md"));
    }

    #[test]
    fn placing_an_item_in_the_bin_queues_nothing_and_another_refusal_still_fails() {
        let (_dir, folder) = moved_and_refused_as_stale("http://127.0.0.1:1".into());
        let place = |item: &str| folder.place(item, "New.md", &Withheld::new());
        {
            let conn = folder.core.conn().unwrap();
            for id in ["binned", "live"] {
                let note = store::testing::note(id, "New", "", "2026-01-01T00:00:00Z");
                store::put_server_item(&conn, &note, None, &Catalog::empty()).unwrap();
            }
            let settings = store::testing::note("folder", "Folder", "", "2026-01-01T00:00:00Z");
            store::put_server_item(&conn, &settings, None, &Catalog::empty()).unwrap();
            for id in ["binned", "folder"] {
                store::set_item_state(&conn, id, ItemState::Trashed, &store::now_iso()).unwrap();
            }
        }
        assert!(!place("binned").unwrap());
        assert!(!place("gone").unwrap());
        place("live").expect_err("the folder itself is in the bin");
    }

    fn bound_file(path: &str) -> state::Bound {
        state::Bound {
            path: path.into(),
            item_id: "note".into(),
            identity: None,
            volume: state::Volume::Own,
            content_hash: "hash".into(),
            presentation: None,
            blob: None,
            written_hash: None,
            links: Vec::new(),
            embeds: Vec::new(),
            lines: Vec::new(),
            edit_line: None,
            held: None,
            writes: state::Writes::default(),
            bases: Default::default(),
        }
    }

    #[test]
    fn a_due_copy_given_way_with_a_form_write_behind_its_move_keeps_its_file_at_the_newer_version()
    {
        for due in [false, true] {
            let server = crate::scripted::Scripted::start();
            server.on(
                "/items/note/edges",
                vec![placements_listed(2, "First/Plan.md")],
            );
            let (_dir, folder) = moved_and_refused_as_stale(server.url());
            {
                let conn = folder.core.conn().unwrap();
                let mut bound = bound_file("Second/Plan.md");
                bound.bases = super::super::bases::Bases::fresh();
                bound.bases.copy_of = Some("original".into());
                bound.bases.placement_due = due;
                state::bind(&conn, &bound).unwrap();
                // The refusal record holds only while the folder's settings item is the version it names.
                let settings = store::testing::note("folder", "Folder", "", "2026-01-01T00:00:00Z");
                store::put_server_item(&conn, &settings, None, &Catalog::empty()).unwrap();
            }
            folder
                .core
                .update_edge(
                    "placed",
                    &EdgeEdit {
                        properties: json!({ "form": { "keys": [] } })
                            .as_object()
                            .unwrap()
                            .clone(),
                        base_version: Some(1),
                        ..Default::default()
                    },
                )
                .unwrap();
            store::block_unanswered(
                &folder.core.conn().unwrap(),
                BlockedReason::ConflictUnresolved,
            )
            .unwrap();
            assert_eq!(reported(&folder).len(), 2, "the form write is queued");
            let mut report = drained(reported(&folder));
            assert_eq!(folder.settle_placements(&mut report, false).unwrap().0, 1);
            assert!(
                store::queued_writes(&folder.core.conn().unwrap())
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(held_path(&folder).as_deref(), Some("First/Plan.md"));
            let held = folder.withheld().unwrap().remove("note");
            let bound = state::bound_to_item(&folder.core.conn().unwrap(), "note")
                .unwrap()
                .unwrap();
            assert!(!bound.bases.placement_due);
            if due {
                let held = held.expect("a refusal that keeps the file");
                assert!(held.refused());
                assert_eq!(
                    (held.path.as_str(), held.at, held.from.as_deref()),
                    (
                        "Second/Plan.md",
                        Some(("placed".to_string(), 2)),
                        Some("First/Plan.md")
                    )
                );
            } else {
                // The witness: an item whose placement is not due follows the server's placement.
                assert_eq!(held, None);
            }
        }
    }

    #[test]
    fn a_placement_ends_only_with_the_last_file_bound_to_its_item() {
        let (_dir, folder) = moved_and_refused_as_stale("http://127.0.0.1:1".into());
        {
            let conn = folder.core.conn().unwrap();
            state::bind(&conn, &bound_file("Plan.md")).unwrap();
            state::bind(&conn, &bound_file("Copy.md")).unwrap();
        }
        assert_eq!(folder.end_placement("note", "Plan.md").unwrap(), 0);
        assert!(
            folder.placement("note").unwrap().is_some(),
            "the placement ended while another file here was bound to the item"
        );
        state::unbind(&folder.core.conn().unwrap(), "Copy.md").unwrap();
        assert_eq!(folder.end_placement("note", "Plan.md").unwrap(), 1);
        assert!(folder.placement("note").unwrap().is_none());
        assert_eq!(
            folder.end_placement("note", "Plan.md").unwrap(),
            0,
            "a second end found a placement to end"
        );
    }

    #[test]
    fn a_key_places_by_the_grant_the_server_would_resolve() {
        let key = |grants: Value| json!({ "edge_permissions": grants });
        assert!(places(&key(json!({ "in-folder": "write" }))));
        assert!(places(&key(json!({ "*": "write" }))));
        assert!(!places(&key(json!({ "*": "write", "in-folder": "read" }))));
        assert!(!places(&key(json!({ "references": "write" }))));
        assert!(!places(&json!({})));
    }
}
