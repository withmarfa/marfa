//! A file renders from its item, its edges, the items at their other ends, the names, the types, the settings and its own binding; a change to any of these marks the items it touches.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};

use super::{Catalog, Folder, Names, PLACEMENT_EDGE, Result, Settings, state};

const MOST_CHANGED: usize = 4096;

pub(super) const FULL_RENDER: Duration = Duration::from_secs(60 * 60);

#[derive(Default)]
pub(super) struct Selection {
    last: Option<Baseline>,
    rendered_all_at: Option<Instant>,
    missed: Vec<String>,
    owed: HashSet<String>,
    named: HashSet<String>,
    widen: bool,
}

impl std::fmt::Debug for Selection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Selection")
            .field("chosen", &self.last.is_some())
            .field("rendered_all_at", &self.rendered_all_at)
            .field("missed", &self.missed)
            .finish_non_exhaustive()
    }
}

struct Baseline {
    change: i64,
    generation: u64,
    settings: Settings,
    bound: HashMap<String, state::Binding>,
    names: Names,
    settled: HashSet<String>,
    members: HashSet<String>,
    shown: HashSet<String>,
}

struct Changes {
    changed: HashSet<String>,
    moved: HashSet<String>,
    rebound: HashSet<String>,
}

pub(super) struct Pick {
    change: i64,
    generation: u64,
    bound: HashMap<String, state::Binding>,
    reached: Option<HashSet<String>>,
    read: HashSet<String>,
    checking: bool,
    settled_before: HashSet<String>,
    settled: RefCell<HashSet<String>>,
    missed: RefCell<Vec<String>>,
    named: HashSet<String>,
}

pub(super) struct Narrow {
    pub(super) read: HashSet<String>,
    pub(super) members: HashSet<String>,
    pub(super) shown: HashSet<String>,
    pub(super) unread: usize,
}

impl Selection {
    /// Called before the pull reads the copy, so a change made while it runs is one the next pull finds.
    pub(super) fn begin(&self, folder: &Folder) -> Result<Pick> {
        let conn = folder.core.conn()?;
        Ok(Pick {
            change: crate::store::last_change(&conn, crate::store::Changes::Items)?,
            generation: crate::reach::generation(&conn)?,
            bound: state::bindings(&conn)?,
            reached: None,
            read: HashSet::new(),
            checking: false,
            settled_before: HashSet::new(),
            settled: RefCell::default(),
            missed: RefCell::default(),
            named: HashSet::new(),
        })
    }

    fn holding(&self, pick: &Pick, settings: &Settings) -> Option<&Baseline> {
        self.last
            .as_ref()
            .filter(|last| last.generation == pick.generation && last.settings == *settings)
    }

    fn changes(folder: &Folder, last: &Baseline, pick: &Pick) -> Result<Option<Changes>> {
        let changed = {
            let conn = folder.core.conn()?;
            crate::store::changed_since(
                &conn,
                crate::store::Changes::Items,
                last.change,
                MOST_CHANGED,
            )?
        };
        let Some(changed) = changed else {
            return Ok(None);
        };
        let mut moved = HashSet::new();
        let mut rebound = HashSet::new();
        for path in last.bound.keys().chain(pick.bound.keys()) {
            match (last.bound.get(path), pick.bound.get(path)) {
                (Some(before), Some(now)) if before.item_id == now.item_id => {
                    if before != now {
                        rebound.insert(now.item_id.clone());
                    }
                }
                (before, now) => {
                    moved.extend(before.into_iter().chain(now).map(|b| b.item_id.clone()));
                }
            }
        }
        Ok(Some(Changes {
            changed,
            moved,
            rebound,
        }))
    }

    fn with_neighbors(folder: &Folder, changed: &HashSet<String>) -> Result<HashSet<String>> {
        let mut reached = changed.clone();
        if !neighbors_left_out() {
            let conn = folder.core.conn()?;
            for id in changed {
                for (source, target) in crate::store::edge_neighbors(&conn, id, PLACEMENT_EDGE)? {
                    reached.insert(source);
                    reached.insert(target);
                }
            }
        }
        Ok(reached)
    }

    pub(super) fn narrow(
        &mut self,
        folder: &Folder,
        pick: &mut Pick,
        settings: &Settings,
        catalog: &Catalog,
    ) -> Result<Option<Narrow>> {
        // `beneath` walks edges from its root down, so an edge changed above an item takes it in or leaves it out.
        if std::mem::take(&mut self.widen)
            || self.full_render_due()
            || settings.query.beneath.is_some()
            || self.holding(pick, settings).is_none()
        {
            return Ok(None);
        }
        let last = self.last.as_ref().expect("a baseline that holds");
        let Some(Changes {
            mut changed,
            moved,
            rebound,
        }) = Self::changes(folder, last, pick)?
        else {
            return Ok(None);
        };
        let renamed: BTreeSet<String> = changed.iter().chain(&moved).cloned().collect();
        let paths: Vec<(String, String)> = pick
            .bound
            .iter()
            .filter(|(_, bound)| renamed.contains(&bound.item_id))
            .map(|(path, bound)| (path.clone(), bound.item_id.clone()))
            .collect();
        let last = self.last.as_mut().expect("a baseline that holds");
        let differing = last
            .names
            .refresh(&*folder.core.conn()?, catalog, &renamed, &paths)?;
        // At once: a pull that ends here, to a full one or by an error, would not find these names again.
        self.owed.extend(differing.iter().cloned());
        let differing: HashSet<String> = differing.into_iter().collect();
        self.owed.extend(Self::with_neighbors(folder, &differing)?);
        let withheld = folder.withheld()?;
        self.owed.extend(folder.take_released()?);
        changed.extend(moved);
        changed.extend(differing);
        let mut reached = Self::with_neighbors(folder, &changed)?;
        reached.extend(rebound);
        reached.extend(self.owed.iter().cloned());
        reached.extend(self.named.iter().cloned());
        let last = self.last.as_mut().expect("a baseline that holds");
        let ids: Vec<String> = reached.iter().cloned().collect();
        let held = folder.core.held_among(settings, &ids)?;
        for id in &ids {
            if held.contains(id) {
                last.members.insert(id.clone());
            } else {
                last.members.remove(id);
            }
        }
        let bound_items: HashSet<&String> = pick.bound.values().map(|b| &b.item_id).collect();
        for id in last.members.iter().chain(bound_items.iter().copied()) {
            if !last.settled.contains(id) {
                reached.insert(id.clone());
            }
        }
        #[cfg(debug_assertions)]
        if crate::fault::fails(|| "folder-selection-narrow") {
            reached.clear();
        }
        let mut read = reached.clone();
        for id in bound_items {
            if !last.members.contains(id) && !last.shown.contains(id) {
                read.insert(id.clone());
            }
        }
        {
            let conn = folder.core.conn()?;
            read.extend(state::unmatched(&conn)?);
            read.extend(state::journaled(&conn)?.into_iter().map(|row| row.item_id));
            read.extend(
                state::every_carried(&conn)?
                    .iter()
                    .map(|record| record.item_id().to_string()),
            );
            let paused: HashSet<String> = state::paused(&conn, state::Removal::Pull)?
                .into_iter()
                .collect();
            read.extend(
                pick.bound
                    .iter()
                    .filter(|(path, _)| paused.contains(*path))
                    .map(|(_, bound)| bound.item_id.clone()),
            );
        }
        read.extend(withheld.into_keys());
        // Where an attachment's file goes rests on every document it is attached to, so a pull reads them all together.
        if !attached_together(folder, &mut read)? {
            return Ok(None);
        }
        let unread = last.settled.iter().filter(|id| !read.contains(*id)).count();
        let shown = last
            .shown
            .iter()
            .filter(|id| !read.contains(*id))
            .cloned()
            .collect();
        self.owed.extend(reached.iter().cloned());
        pick.named = self.named.clone();
        pick.reached = Some(reached);
        pick.read = read.clone();
        pick.settled_before = last.settled.clone();
        Ok(Some(Narrow {
            read,
            members: last.members.clone(),
            shown,
            unread,
        }))
    }

    pub(super) fn names(&self) -> Option<&Names> {
        self.last.as_ref().map(|last| &last.names)
    }

    pub(super) fn name_pinned(
        &mut self,
        folder: &Folder,
        pick: &Pick,
        catalog: &Catalog,
        pinned: &[String],
    ) -> Result<()> {
        let Some(last) = self.last.as_mut() else {
            return Ok(());
        };
        if pinned.is_empty() {
            return Ok(());
        }
        let ids: BTreeSet<String> = pinned.iter().cloned().collect();
        let paths: Vec<(String, String)> = pick
            .bound
            .iter()
            .filter(|(_, bound)| ids.contains(&bound.item_id))
            .map(|(path, bound)| (path.clone(), bound.item_id.clone()))
            .collect();
        let mut differing = last
            .names
            .refresh(&*folder.core.conn()?, catalog, &ids, &paths)?;
        differing.retain(|id| !ids.contains(id));
        let differing: HashSet<String> = differing.into_iter().collect();
        self.named.extend(Self::with_neighbors(folder, &differing)?);
        self.named.extend(differing);
        Ok(())
    }

    pub(super) fn widen(&mut self) {
        self.widen = true;
    }

    pub(super) fn choose(
        &self,
        folder: &Folder,
        pick: &mut Pick,
        settings: &Settings,
        names: &Names,
    ) -> Result<()> {
        let Some(last) = self.holding(pick, settings) else {
            return Ok(());
        };
        let Some(Changes {
            mut changed,
            moved,
            rebound,
        }) = Self::changes(folder, last, pick)?
        else {
            return Ok(());
        };
        changed.extend(moved);
        changed.extend(names.differing(&last.names));
        changed.extend(self.owed.iter().cloned());
        changed.extend(self.named.iter().cloned());
        let mut reached = Self::with_neighbors(folder, &changed)?;
        reached.extend(rebound);
        #[cfg(debug_assertions)]
        if crate::fault::fails(|| "folder-selection-narrow") {
            reached.clear();
        }
        pick.checking = self.full_render_due();
        pick.named = self.named.clone();
        pick.reached = Some(reached);
        pick.settled_before = last.settled.clone();
        Ok(())
    }

    pub(super) fn end(
        &mut self,
        pick: Pick,
        settings: &Settings,
        names: Names,
        members: HashSet<String>,
        shown: HashSet<String>,
    ) {
        if pick.reached.is_none() || pick.checking {
            self.rendered_all_at = Some(crate::clock::now());
        }
        self.owed.clear();
        self.named.retain(|id| !pick.named.contains(id));
        self.missed.extend(pick.missed.into_inner());
        self.last = Some(Baseline {
            change: pick.change,
            generation: pick.generation,
            settings: settings.clone(),
            bound: pick.bound,
            names,
            settled: pick.settled.into_inner(),
            members,
            shown,
        });
    }

    pub(super) fn end_narrow(&mut self, pick: Pick, shown: HashSet<String>) {
        self.owed.clear();
        self.named.retain(|id| !pick.named.contains(id));
        let Some(last) = self.last.as_mut() else {
            return;
        };
        let reached = pick.reached.unwrap_or_default();
        last.settled.retain(|id| !reached.contains(id));
        last.settled.extend(pick.settled.into_inner());
        last.shown.retain(|id| !reached.contains(id));
        last.shown.extend(shown);
        last.change = pick.change;
        last.generation = pick.generation;
        last.bound = pick.bound;
    }

    /// What the files were rendered from says nothing of the disk once the folder's directory comes back.
    pub(super) fn forget(&mut self) {
        self.last = None;
        self.owed.clear();
        self.named.clear();
    }

    pub(super) fn full_render_due(&self) -> bool {
        self.last.is_some()
            && self
                .rendered_all_at
                .is_none_or(|at| crate::clock::now().saturating_duration_since(at) >= FULL_RENDER)
    }

    pub(super) fn take_missed(&mut self) -> Vec<String> {
        std::mem::take(&mut self.missed)
    }

    #[cfg(all(test, debug_assertions))]
    pub(super) fn render_all_next(&mut self) {
        self.rendered_all_at = None;
    }
}

impl Pick {
    fn unreached(&self, item_id: &str) -> bool {
        self.reached
            .as_ref()
            .is_some_and(|reached| !reached.contains(item_id))
            && self.settled_before.contains(item_id)
    }

    pub(super) fn leaves(&self, item_id: &str) -> bool {
        !self.read.is_empty() && !self.read.contains(item_id)
    }

    pub(super) fn skips(&self, item_id: &str) -> bool {
        !self.checking && self.unreached(item_id)
    }

    pub(super) fn rewrote(&self, item_id: &str, path: &str) {
        if self.checking && self.unreached(item_id) {
            #[cfg(debug_assertions)]
            crate::fault::hold(|| "folder-render-missed");
            self.missed.borrow_mut().push(path.to_string());
        }
    }

    pub(super) fn settle(&self, item_id: &str) {
        self.settled.borrow_mut().insert(item_id.to_string());
    }
}

pub(super) const MOST_ATTACHED: usize = 4096;

fn attached_together(folder: &Folder, read: &mut HashSet<String>) -> Result<bool> {
    let conn = folder.core.conn()?;
    let mut statement = conn.prepare_cached(
        "SELECT from_id, to_id FROM edges
          WHERE (from_id = ?1 OR to_id = ?1) AND edge_type = ?2",
    )?;
    let mut next: Vec<String> = read.iter().cloned().collect();
    while let Some(id) = next.pop() {
        let ends = statement
            .query_map(rusqlite::params![id, super::ATTACHMENT_EDGE], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (source, target) in ends {
            for end in [source, target] {
                if read.insert(end.clone()) {
                    next.push(end);
                }
            }
        }
        if read.len() > most_attached() {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
thread_local! {
    pub(super) static ATTACHED_LIMIT: std::cell::Cell<usize> =
        const { std::cell::Cell::new(MOST_ATTACHED) };

    pub(super) static LEAVE_OUT_NEIGHBORS: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

fn most_attached() -> usize {
    #[cfg(test)]
    return ATTACHED_LIMIT.with(std::cell::Cell::get);
    #[cfg(not(test))]
    MOST_ATTACHED
}

fn neighbors_left_out() -> bool {
    #[cfg(test)]
    return LEAVE_OUT_NEIGHBORS.with(std::cell::Cell::get);
    #[cfg(not(test))]
    false
}
