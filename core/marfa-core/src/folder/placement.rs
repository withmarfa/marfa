use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::bases::CopyPlacement;
use super::{Folder, state};
use crate::drain::{DrainReport, ReadBack};
use crate::error::CoreError;
use crate::model::{
    BlockedReason, Edge, EdgeDraft, EdgeEdit, Item, QueuedWrite, Subject, Verdict, WriteKind,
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

enum CopyAsked {
    Placed { copy: String, path: String },
    Moved { copy: String, path: String },
}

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
        Ok(self
            .core
            .edges_from(item_id)?
            .into_iter()
            .filter(|edge| edge.edge_type == PLACEMENT_EDGE && edge.to_id == self.folder)
            .min_by_key(rank_of))
    }

    pub(super) fn placed_here(&self) -> Result<HashMap<String, Vec<Edge>>> {
        let mut placed: HashMap<String, Vec<Edge>> = HashMap::new();
        for edge in self.core.edges_to(&self.folder)? {
            if edge.edge_type != PLACEMENT_EDGE {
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
        self.place_with(item_id, path, None, withheld)
    }

    pub(super) fn place_with(
        &self,
        item_id: &str,
        path: &str,
        form: Option<Value>,
        withheld: &Withheld,
    ) -> Result<bool> {
        Ok(self.placing(item_id, path, form, withheld)?.is_some())
    }

    fn placing(
        &self,
        item_id: &str,
        path: &str,
        form: Option<Value>,
        withheld: &Withheld,
    ) -> Result<Option<String>> {
        if withheld
            .get(item_id)
            .is_some_and(|refused| refused.path == path)
        {
            return Ok(None);
        }
        if crate::fault::named("purge-before-placement").as_deref() == Some(item_id) {
            store::purge_item(&*self.core.conn()?, item_id)?;
        }
        let placed = self.queue_placement(item_id, path, form);
        match placed {
            Err(_) if !crate::store::item_held(&*self.core.conn()?, item_id)? => Ok(None),
            placed => placed,
        }
    }

    pub(super) fn end_placement(&self, item_id: &str, leaving: &str) -> Result<usize> {
        if state::bound_beside(&*self.core.conn()?, item_id, leaving)? {
            return Ok(0);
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
        item_id: &str,
        path: &str,
        form: Option<Value>,
    ) -> Result<Option<String>> {
        let mut properties = Map::new();
        properties.insert(PATH_PROPERTY.into(), Value::String(path.into()));
        if let Some(form) = form {
            properties.insert(super::form::FORM_PROPERTY.into(), form);
        }
        match self.placement(item_id)? {
            Some(edge)
                if path_of(&edge).is_some_and(|held| marfa_rules::names::same(held, path)) =>
            {
                Ok(None)
            }
            Some(edge) => Ok(self
                .core
                .update_edge(
                    &edge.id,
                    &EdgeEdit {
                        properties,
                        base_version: Some(edge.version),
                        ..Default::default()
                    },
                )?
                .map(|write| write.id)),
            None => Ok(Some(
                self.core
                    .create_edge(&EdgeDraft {
                        from_id: item_id.to_string(),
                        to_id: self.folder.clone(),
                        edge_type: PLACEMENT_EDGE.into(),
                        properties,
                        id: None,
                    })?
                    .id,
            )),
        }
    }

    pub(super) fn withheld(&self) -> Result<Withheld> {
        let mut withheld = self.refused_placements()?;
        self.hold_unsettled_copies(&mut withheld)?;
        Ok(withheld)
    }

    // folder-files/unproven-copy-placed-unread
    fn hold_unsettled_copies(&self, withheld: &mut Withheld) -> Result<()> {
        let copies = state::bound_to_copies(&*self.core.conn()?)?;
        for bound in copies {
            let taken = match bound.bases.copy_placement {
                Some(CopyPlacement::Due) => false,
                Some(CopyPlacement::Taken) => true,
                _ => continue,
            };
            if bound.held.is_some()
                || withheld.contains_key(&bound.item_id)
                || !self.placed_elsewhere(&bound)?
            {
                continue;
            }
            let asking = taken
                || self
                    .copy_placement_asked(&bound.item_id)?
                    .iter()
                    .any(|row| row.verdict != Some(Verdict::Refused) || gives_way(row));
            if asking {
                withheld.insert(
                    bound.item_id,
                    Held {
                        path: bound.path,
                        at: None,
                        from: None,
                    },
                );
            }
        }
        Ok(())
    }

    fn placed_elsewhere(&self, bound: &state::Bound) -> Result<bool> {
        Ok(self
            .placement(&bound.item_id)?
            .as_ref()
            .and_then(path_of)
            .is_some_and(|path| !marfa_rules::names::same(path, &bound.path)))
    }

    fn copy_placement_asked(&self, copy: &str) -> Result<Vec<QueuedWrite>> {
        self.copy_placement_writes(copy, WriteKind::CreateEdge)
    }

    fn copy_placement_moved(&self, bound: &state::Bound) -> Result<Option<String>> {
        let rows = self.copy_placement_writes(&bound.item_id, WriteKind::UpdateEdge)?;
        for row in rows.into_iter().rev() {
            if asked_path(&store::payload_of(&*self.core.conn()?, &row.id)?)
                .is_some_and(|asked| marfa_rules::names::same(&asked, &bound.path))
            {
                return Ok(Some(row.id));
            }
        }
        Ok(None)
    }

    fn copy_placement_writes(&self, copy: &str, kind: WriteKind) -> Result<Vec<QueuedWrite>> {
        let rows = store::read_writes(
            &*self.core.conn()?,
            "WHERE kind = ?1 AND item_id = ?2 AND to_id = ?3
               AND (verdict IS NULL OR verdict IN (?4, ?5, ?6))",
            [
                kind.as_str(),
                copy,
                self.folder.as_str(),
                Verdict::Blocked.as_str(),
                Verdict::Dead.as_str(),
                Verdict::Refused.as_str(),
            ],
        )?;
        let mut asked = Vec::new();
        for row in rows {
            if self.places_by(&row)? {
                asked.push(row);
            }
        }
        Ok(asked)
    }

    pub(super) fn settle_copy_placement(
        &self,
        bound: &state::Bound,
    ) -> Result<Option<CopyPlacement>> {
        let settled = match &bound.bases.copy_placement {
            None => return Ok(None),
            Some(CopyPlacement::Due) => {
                self.placement(&bound.item_id)?
                    .is_some_and(|edge| edge.version > 0)
                    && self.copy_placement_asked(&bound.item_id)?.is_empty()
            }
            // The move can be queued with the mark not yet moved on to it.
            Some(CopyPlacement::Taken) => match self.copy_placement_moved(bound)? {
                Some(write) => {
                    let moving = Some(CopyPlacement::Moving(write));
                    self.mark_copy_placement(&bound.item_id, &bound.path, moving.clone())?;
                    return Ok(moving);
                }
                None => !self.placed_elsewhere(bound)?,
            },
            Some(CopyPlacement::Moving(write)) => {
                store::queued_write(&*self.core.conn()?, write)?.is_none()
            }
        };
        if settled {
            self.mark_copy_placement(&bound.item_id, &bound.path, None)?;
            return Ok(None);
        }
        Ok(bound.bases.copy_placement.clone())
    }

    fn mark_copy_placement(
        &self,
        copy: &str,
        path: &str,
        marked: Option<CopyPlacement>,
    ) -> Result<()> {
        let conn = self.core.conn()?;
        if let Some(mut bound) = state::bound_at(&conn, path)?
            && bound.item_id == copy
        {
            bound.bases.copy_placement = marked;
            state::bind(&conn, &bound)?;
        }
        Ok(())
    }

    // Answers as `withheld` only for an item with no placement here, which it never holds as an unsettled copy.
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
                    if edge.id == *id && path_of(edge) == Some(from.as_str())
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
            if gives_way(&row) || !self.places_by(&row)? {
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
                        .filter(|from| *from != path),
                    None => None,
                };
                refused.push((item, Held { path, at, from }));
            }
        }
        if !refused.is_empty() {
            self.remember_refused(refused)?;
        }
        Ok(())
    }

    fn give_way(&self, watched: bool) -> Result<(usize, HashSet<String>, bool)> {
        let queue = give_way_candidates(&*self.core.conn()?)?;
        let mut latest: Vec<QueuedWrite> = Vec::new();
        for row in queue {
            if !gives_way(&row) || !self.places_by(&row)? {
                continue;
            }
            match latest.iter_mut().find(|held| held.edge_id == row.edge_id) {
                Some(held) => *held = row,
                None => latest.push(row),
            }
        }
        let mut unread = self
            .unread_give_ways
            .lock()
            .map_err(|_| CoreError::Store("the give-way record was poisoned".into()))?;
        unread.retain(|_, at| crate::clock::now().saturating_duration_since(*at) < GIVE_WAY_REREAD);
        let mut gave_way = 0;
        let mut withdrawn = HashSet::new();
        let mut moved = false;
        for row in latest {
            if watched && unread.contains_key(&row.id) {
                continue;
            }
            let asked = self.copy_asked(&row)?;
            let taking = match &asked {
                Some(CopyAsked::Placed { copy, .. }) => Some(copy.as_str()),
                _ => None,
            };
            match self.take_servers_placement(&row, taking) {
                Ok(Some(left)) => {
                    gave_way += 1;
                    withdrawn.extend(left);
                    if let Some(asked) = asked {
                        if crate::fault::named("copy-placement-move-fails").is_some() {
                            return Err(CoreError::Store(
                                "injected failure to move a copy's placement".into(),
                            ));
                        }
                        moved |= self.place_copy_at_its_file(asked)?;
                    }
                }
                Ok(None) => {}
                Err(error) if !goes_on(&error) => return Err(error),
                Err(error) => {
                    if watched {
                        unread.insert(row.id, crate::clock::now());
                    }
                    if error.is_environmental() {
                        break;
                    }
                }
            }
        }
        Ok((gave_way, withdrawn, moved))
    }

    // Read before giving way withdraws the write and its payload.
    fn copy_asked(&self, row: &QueuedWrite) -> Result<Option<CopyAsked>> {
        let Some(copy) = row.item_id.clone() else {
            return Ok(None);
        };
        let Some(bound) = state::bound_to_item(&*self.core.conn()?, &copy)? else {
            return Ok(None);
        };
        if bound.bases.copy_of.is_none() || bound.held.is_some() {
            return Ok(None);
        }
        Ok(match (&row.kind, &bound.bases.copy_placement) {
            (WriteKind::CreateEdge, Some(CopyPlacement::Due)) => Some(CopyAsked::Placed {
                copy,
                path: bound.path,
            }),
            (WriteKind::UpdateEdge, Some(CopyPlacement::Moving(write)))
                if *write == row.id
                    && asked_path(&store::payload_of(&*self.core.conn()?, &row.id)?)
                        .is_some_and(|asked| marfa_rules::names::same(&asked, &bound.path)) =>
            {
                Some(CopyAsked::Moved {
                    copy,
                    path: bound.path,
                })
            }
            _ => None,
        })
    }

    pub(super) fn move_taken_copy(&self, bound: &state::Bound) -> Result<bool> {
        self.place_copy_at_its_file(CopyAsked::Placed {
            copy: bound.item_id.clone(),
            path: bound.path.clone(),
        })
    }

    fn place_copy_at_its_file(&self, asked: CopyAsked) -> Result<bool> {
        match asked {
            // folder-files/unproven-copy-placed
            CopyAsked::Placed { copy, path } => {
                // Not `withheld`, which holds this copy at its file's path until the move is queued.
                let moving = self.placing(&copy, &path, None, &self.refused_placements()?)?;
                let moved = moving.is_some();
                self.mark_copy_placement(&copy, &path, moving.map(CopyPlacement::Moving))?;
                Ok(moved)
            }
            // folder-files/unproven-copy-placed-newer
            CopyAsked::Moved { copy, path } => {
                self.mark_copy_placement(&copy, &path, None)?;
                let Some(current) = self.placement(&copy)? else {
                    return Ok(false);
                };
                let from = path_of(&current).map(str::to_string);
                if from
                    .as_deref()
                    .is_none_or(|from| marfa_rules::names::same(from, &path))
                {
                    return Ok(false);
                }
                self.remember_refused(vec![(
                    copy,
                    Held {
                        path,
                        at: Some((current.id, current.version)),
                        from,
                    },
                )])?;
                Ok(false)
            }
        }
    }

    fn places_by(&self, row: &QueuedWrite) -> Result<bool> {
        if row.to_id.as_deref() != Some(self.folder.as_str()) {
            return Ok(false);
        }
        let conn = self.core.conn()?;
        let edge_type = match row.kind {
            WriteKind::CreateEdge => {
                serde_json::from_str::<Value>(&store::payload_of(&conn, &row.id)?)
                    .ok()
                    .and_then(|body| {
                        body.get("edge_type")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
            }
            WriteKind::UpdateEdge => match row.edge_id.as_deref() {
                Some(id) => store::edge_ends(&conn, id)?.map(|edge| edge.edge_type),
                None => None,
            },
            _ => None,
        };
        Ok(edge_type.as_deref() == Some(PLACEMENT_EDGE))
    }

    fn take_servers_placement(
        &self,
        answered: &QueuedWrite,
        taking: Option<&str>,
    ) -> Result<Option<Vec<String>>> {
        let (Some(source), Some(edge_id)) =
            (answered.item_id.as_deref(), answered.edge_id.as_deref())
        else {
            return Ok(None);
        };
        let through = (answered.kind != WriteKind::CreateEdge).then_some(answered.id.as_str());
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
            let withdrawn = store::withdraw_edge_writes(&tx, edge_id, through)?;
            #[cfg(debug_assertions)]
            crate::fault::hold(|| "folder-give-way-withdrawn");
            for read in &reads {
                crate::drain::apply_read_back(&tx, read)?;
            }
            // folder-files/unproven-copy-placed-stopped: marked in this transaction, so a stop before the move is queued still owes it.
            if let Some(copy) = taking
                && let Some(mut bound) = state::bound_to_item(&tx, copy)?
                && bound.bases.copy_placement == Some(CopyPlacement::Due)
            {
                bound.bases.copy_placement = Some(CopyPlacement::Taken);
                state::bind(&tx, &bound)?;
            }
            tx.commit()?;
            Ok(Some(withdrawn))
        })();
        result.map_err(|error| {
            context
                .failed(&self.core, error)
                .unwrap_or_else(|error| error)
        })
    }

    #[cfg(all(test, debug_assertions))]
    pub(super) fn withhold(&self, item_id: &str, path: &str) -> Result<()> {
        self.remember_refused(vec![(
            item_id.to_string(),
            Held {
                path: path.to_string(),
                at: None,
                from: None,
            },
        )])
    }

    fn remember_refused(&self, placements: Vec<(String, Held)>) -> Result<()> {
        let mut record = match self.refused()? {
            Some(record) => record,
            None => Refused {
                key: self.key_state().ok(),
                settings: self.settings_version()?.unwrap_or(0),
                placements: Withheld::new(),
            },
        };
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

fn give_way_candidates(conn: &rusqlite::Connection) -> Result<Vec<QueuedWrite>> {
    store::read_writes(
        conn,
        "WHERE (kind = ?1 AND verdict = ?2) OR (verdict = ?3 AND reason = ?4)",
        [
            WriteKind::CreateEdge.as_str(),
            Verdict::Refused.as_str(),
            Verdict::Blocked.as_str(),
            BlockedReason::ConflictUnresolved.as_str(),
        ],
    )
}

fn gives_way(row: &QueuedWrite) -> bool {
    let duplicate = row.verdict == Some(Verdict::Refused)
        && row.kind == WriteKind::CreateEdge
        && row.answer.as_deref().is_some_and(is_duplicate);
    duplicate || row.blocked_reason() == Some(BlockedReason::ConflictUnresolved)
}

fn goes_on(error: &CoreError) -> bool {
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

pub(super) fn beside(path: &str, taken: impl Fn(&str) -> bool) -> String {
    let (dir, name) = match path.rsplit_once('/') {
        Some((dir, name)) => (format!("{dir}/"), name),
        None => (String::new(), path),
    };
    let (stem, extension) = super::names::split_extension(name);
    let (stem, _) = super::names::unnumbered(stem);
    (2u64..)
        .map(|n| {
            let name = super::names::fitted(stem, &format!(" ({n}){extension}"));
            format!("{dir}{name}")
        })
        .find(|candidate| !taken(candidate))
        .unwrap_or_else(|| path.to_string())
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
        assert_eq!(beside("Shared.md", free), "Shared (4).md");
        assert_eq!(beside("Shared (2).md", free), "Shared (4).md");
        assert_eq!(beside("a/Plan (x).md", |_| false), "a/Plan (x) (2).md");
        assert_eq!(beside("README", |_| false), "README (2)");
        let cut = format!("{}.md", "\u{65e5}".repeat(84));
        let numbered = beside(&format!("a/{cut}"), |_| false);
        assert_eq!(numbered, format!("a/{} (2).md", "\u{65e5}".repeat(82)));
        let long = format!("{}.md", "x".repeat(252));
        let taken = [format!("{} (2).md", "x".repeat(248))];
        assert_eq!(
            beside(&long, |candidate| taken
                .iter()
                .any(|held| held == candidate)),
            format!("{} (3).md", "x".repeat(248))
        );
    }

    fn moved_and_refused_as_stale(url: String) -> (tempfile::TempDir, Folder) {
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
                properties: json!({ "path": "Second/Plan.md" })
                    .as_object()
                    .unwrap()
                    .clone(),
                base_version: Some(1),
                ..Default::default()
            },
        )
        .unwrap();
        store::block_unanswered(&core.conn().unwrap(), BlockedReason::ConflictUnresolved).unwrap();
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
            let giving_way = scope.spawn(|| folder.take_servers_placement(&blocked(&folder), None));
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
                let giving_way =
                    scope.spawn(|| folder.take_servers_placement(&blocked(&folder), None));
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

    fn bound_file(path: &str) -> state::Bound {
        state::Bound {
            path: path.into(),
            item_id: "note".into(),
            identity: None,
            content_hash: "hash".into(),
            presentation: None,
            blob: None,
            written_hash: None,
            links: Vec::new(),
            embeds: Vec::new(),
            lines: Vec::new(),
            edit_line: None,
            held: None,
            own: None,
            writes: state::Writes::default(),
            bases: Default::default(),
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

    fn bound_as_copy(folder: &Folder, marked: Option<CopyPlacement>) {
        let conn = folder.core.conn().unwrap();
        let mut bound = state::bound_at(&conn, "Note.md").unwrap().unwrap();
        bound.bases.copy_of = Some("01a00000-0000-7000-8000-00000000c0f3".into());
        bound.bases.copy_placement = marked;
        state::bind(&conn, &bound).unwrap();
    }

    #[test]
    fn only_a_copys_first_placement_request_and_the_move_it_queued_are_taken_as_the_copys() {
        let (_dir, folder) = super::super::test_support::settled_notes(&["Note.md"]);
        let copy = super::super::test_support::id_at(&folder, "Note.md");
        let asked = |row: &QueuedWrite| match folder.copy_asked(row).unwrap() {
            Some(CopyAsked::Placed { path, .. }) => format!("placed {path}"),
            Some(CopyAsked::Moved { path, .. }) => format!("moved {path}"),
            None => "ordinary".into(),
        };
        let create = store::read_writes(
            &folder.core.conn().unwrap(),
            "WHERE kind = ?1",
            [WriteKind::CreateEdge.as_str()],
        )
        .unwrap()
        .pop()
        .unwrap();
        bound_as_copy(&folder, Some(CopyPlacement::Due));
        assert_eq!(asked(&create), "placed Note.md");
        bound_as_copy(&folder, None);
        assert_eq!(
            asked(&create),
            "ordinary",
            "a later request to place a settled copy"
        );

        {
            let conn = folder.core.conn().unwrap();
            conn.execute("DELETE FROM queue", []).unwrap();
            conn.execute("DELETE FROM edges WHERE edge_type = ?1", [PLACEMENT_EDGE])
                .unwrap();
            let mut placed =
                store::testing::wire_edge("e-copy-placed", &copy, &folder.folder, PLACEMENT_EDGE);
            placed
                .properties
                .insert(PATH_PROPERTY.into(), "Elsewhere.md".into());
            store::upsert_edge(&conn, &placed).unwrap();
        }
        let moved = folder
            .placing(&copy, "Note.md", None, &Withheld::new())
            .unwrap()
            .unwrap();
        let moved = store::queued_write(&folder.core.conn().unwrap(), &moved)
            .unwrap()
            .unwrap();
        assert_eq!(moved.kind, WriteKind::UpdateEdge);
        bound_as_copy(&folder, Some(CopyPlacement::Moving(moved.id.clone())));
        assert_eq!(asked(&moved), "moved Note.md");
        bound_as_copy(&folder, Some(CopyPlacement::Moving("another".into())));
        assert_eq!(
            asked(&moved),
            "ordinary",
            "a move the copy's request did not queue"
        );
        bound_as_copy(&folder, None);
        assert_eq!(
            asked(&moved),
            "ordinary",
            "a person's move of a settled copy"
        );
    }

    #[test]
    fn a_copy_that_took_the_servers_placement_is_held_and_owes_its_move_until_the_move_is_queued() {
        let (_dir, folder) = super::super::test_support::settled_notes(&["Note.md"]);
        let copy = super::super::test_support::id_at(&folder, "Note.md");
        let place_at = |path: &str| {
            let conn = folder.core.conn().unwrap();
            conn.execute("DELETE FROM queue", []).unwrap();
            conn.execute("DELETE FROM edges WHERE edge_type = ?1", [PLACEMENT_EDGE])
                .unwrap();
            let mut placed =
                store::testing::wire_edge("e-copy-placed", &copy, &folder.folder, PLACEMENT_EDGE);
            placed.properties.insert(PATH_PROPERTY.into(), path.into());
            store::upsert_edge(&conn, &placed).unwrap();
        };
        let bound = || {
            state::bound_at(&folder.core.conn().unwrap(), "Note.md")
                .unwrap()
                .unwrap()
        };
        let held_at = || {
            folder
                .withheld()
                .unwrap()
                .get(&copy)
                .map(|held| held.path.clone())
        };
        place_at("Elsewhere.md");

        // The witness: a copy still marked due with nothing asked is neither held nor kept unsettled.
        bound_as_copy(&folder, Some(CopyPlacement::Due));
        assert_eq!(held_at(), None);
        assert_eq!(folder.settle_copy_placement(&bound()).unwrap(), None);

        bound_as_copy(&folder, Some(CopyPlacement::Taken));
        assert_eq!(held_at().as_deref(), Some("Note.md"));
        assert_eq!(
            folder.settle_copy_placement(&bound()).unwrap(),
            Some(CopyPlacement::Taken),
            "settled on the placement taken from the original"
        );

        let moved = folder
            .placing(&copy, "Note.md", None, &Withheld::new())
            .unwrap()
            .unwrap();
        assert_eq!(
            folder.settle_copy_placement(&bound()).unwrap(),
            Some(CopyPlacement::Moving(moved.clone())),
            "a move queued before the mark moved on to it"
        );
        assert_eq!(
            bound().bases.copy_placement,
            Some(CopyPlacement::Moving(moved))
        );

        place_at("Note.md");
        bound_as_copy(&folder, Some(CopyPlacement::Taken));
        assert_eq!(held_at(), None);
        assert_eq!(folder.settle_copy_placement(&bound()).unwrap(), None);
        assert_eq!(bound().bases.copy_placement, None);
    }
}
