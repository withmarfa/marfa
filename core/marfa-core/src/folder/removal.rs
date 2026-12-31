use std::collections::HashMap;

use serde::Serialize;

use super::elsewhere::{Among, Look, Lost};
use super::to_confirm::{ConfirmKind, refuse_unless_shown};
use super::{
    Departing, Flagged, Folder, Missing, PullReport, Sweep, Unsure, state, state_conflict,
};
use crate::Result;
use crate::model::ItemState;

/// A content hash no bytes have, so the pull after a restore writes the file
/// back rather than taking the missing file as in place.
pub(super) const PUT_BACK: &str = "put-back";

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Confirmed {
    pub deleted: usize,
    pub moved: usize,
    pub unsure: Vec<Unsure>,
    pub removed: usize,
    /// Held new files the confirmation let go of, sent at the next push.
    pub added: usize,
    /// Paused files the volume could not take away safely, each with why. Each stays paused.
    pub refused: Vec<Unsure>,
}

pub(super) struct Paused {
    pub(super) path: String,
    pub(super) item_id: String,
    missing_since: Option<String>,
}

// The items missing at `paths`, whose removal waits.
pub(super) fn missing_at(conn: &rusqlite::Connection, paths: &[String]) -> Result<Vec<Paused>> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let mut by_path: HashMap<String, Vec<state::Journaled>> = HashMap::new();
    for row in state::journaled(conn)? {
        by_path.entry(row.path.clone()).or_default().push(row);
    }
    let mut missing = Vec::new();
    for path in paths {
        match by_path.get(path) {
            Some(rows) => missing.extend(rows.iter().map(|row| Paused {
                path: row.path.clone(),
                item_id: row.item_id.clone(),
                missing_since: (!row.held()).then(|| row.missing_since.clone()),
            })),
            None => {
                if let Some(bound) = state::bound_at(conn, path)? {
                    missing.push(Paused {
                        path: path.clone(),
                        item_id: bound.item_id,
                        missing_since: None,
                    });
                }
            }
        }
    }
    Ok(missing)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Restored {
    /// Missing files the restore's pull wrote back.
    pub put_back: usize,
    /// Missing files the restore's pull could not write back, each with why. Every later pull tries each again.
    pub not_written_back: Vec<Flagged>,
    /// Missing files left alone because they moved to another folder that has yet to take them, each with where.
    pub moved: Vec<Unsure>,
    /// Missing files that may be back where the folder could not be read, each with why. Each stays paused.
    pub unsure: Vec<Unsure>,
    pub restored: usize,
    pub pull: PullReport,
}

/// What a later pull did for the files a restore or a keep did not write back.
#[derive(Debug, Clone)]
pub struct WrittenBack {
    pub written: Vec<String>,
    pub left: Vec<Flagged>,
    pub pull: PullReport,
}

impl Folder {
    /// Lets go of what waits of `kind`, and leaves any other kind waiting. With `digest`, refused `pause_changed`, changing nothing, unless what it answers for is one kind, as the status that gave the digest showed it.
    pub fn confirm(&self, kind: ConfirmKind, digest: Option<&str>) -> Result<Confirmed> {
        self.refuse_if_gone()?;
        self.refuse_while_stopped()?;
        self.refuse_while_waiting()?;
        self.read_own_writes()?;
        let copy = crate::reach::Context::capture(&*self.core.conn()?)?;
        let settings = self.settings()?;
        let lists = settings.lists()?;
        let removals = kind.takes(ConfirmKind::Removals);
        // Read once, with the digest: what joins later waits for its own answer.
        let (paused, pull, held) = {
            let conn = self.core.conn()?;
            refuse_unless_shown(&conn, kind, digest)?;
            let (paused, pull) = if removals {
                (
                    missing_at(&conn, &state::paused(&conn, state::Removal::Disk)?)?,
                    state::paused(&conn, state::Removal::Pull)?,
                )
            } else {
                Default::default()
            };
            let held = if kind.takes(ConfirmKind::Additions) {
                state::paused_additions(&conn)?
            } else {
                Vec::new()
            };
            (paused, pull, held)
        };
        let mut confirmed = Confirmed::default();
        let mut waiting = Vec::new();
        // Allowed before the one scan, which then queues them.
        let released = held
            .iter()
            .filter(|path| self.is_file(self.root.join(path)))
            .count();
        if !held.is_empty() {
            state::set_additions_allowed(&*self.core.conn()?, &held)?;
        }
        if !paused.is_empty() || !held.is_empty() {
            let scanned = self.scan_holding_missing()?;
            confirmed.added = released;
            if !paused.is_empty() {
                waiting = self.confirm_removals(&paused, &scanned, &settings, &mut confirmed)?;
            }
        }
        copy.same_copy(&*self.core.conn()?)?;
        let mut context = crate::reach::Context::capture(&*self.core.conn()?)?;
        let members = self.members(&settings)?;
        for path in &pull {
            let Some(row) = state::bound_at(&*self.core.conn()?, path)? else {
                continue;
            };
            if !matches!(
                self.departing(&row, &members, &settings, &lists)?,
                Departing::Yes
            ) {
                continue;
            }
            match self.take_away(&row, &mut context)? {
                super::pull::TakenAway::Ended(_) => confirmed.removed += 1,
                super::pull::TakenAway::Kept => {}
                super::pull::TakenAway::Refused(reason) | super::pull::TakenAway::Held(reason) => {
                    confirmed.refused.push(Unsure::why(
                        path,
                        format!("Marfa left the file rather than remove it: {reason}"),
                    ))
                }
                super::pull::TakenAway::Busy(reason) => confirmed.refused.push(Unsure::why(
                    path,
                    format!("Marfa left the file for now: {reason}"),
                )),
            }
        }
        if removals {
            let conn = self.core.conn()?;
            let refused: Vec<String> = confirmed
                .refused
                .iter()
                .map(|file| file.path.clone())
                .collect();
            state::set_undecided(&conn, state::Removal::Disk, &waiting)?;
            state::set_undecided(&conn, state::Removal::Pull, &refused)?;
        }
        self.settle_retained()?;
        Ok(confirmed)
    }

    fn confirm_removals(
        &self,
        paused: &[Paused],
        scanned: &super::ScanReport,
        settings: &super::Settings,
        confirmed: &mut Confirmed,
    ) -> Result<Vec<String>> {
        let mut waiting = Vec::new();
        let journaled: HashMap<(String, String), (String, Option<state::Unsure>)> =
            state::journaled(&*self.core.conn()?)?
                .into_iter()
                .map(|row| {
                    let held = match row.kept {
                        Some(state::Kept::Unsure(reason)) => Some(reason),
                        _ => None,
                    };
                    ((row.path, row.item_id), (row.missing_since, held))
                })
                .collect();
        let unread = unread_reason(scanned);
        let volumes = super::detached::Volumes::default();
        let places = self.places(&volumes);
        let now = crate::store::millis_at(crate::clock::system_time());
        let mut missing = Vec::new();
        for Paused {
            path,
            item_id,
            missing_since,
        } in paused
        {
            let bound = state::bound_at(&*self.core.conn()?, path)?;
            let Some(bound) = bound.filter(|bound| &bound.item_id == item_id) else {
                continue;
            };
            let since = journaled.get(&(path.clone(), item_id.clone()));
            let in_grace = match since {
                Some((since, None)) => Some(since),
                Some((_, Some(_))) => None,
                None => missing_since.as_ref(),
            }
            .is_some_and(|since| !super::scan::elapsed_past(since, now, super::RENAME_GRACE));
            let unseen = since.is_none() && missing_since.is_none();
            let away = places
                .away(path, &bound.volume)
                .filter(|_| matches!(since, Some((_, None))));
            let unsure = match self.file_at(&self.root.join(path)) {
                Ok(true) => continue,
                Ok(false) if !scanned.swept => {
                    waiting.push(path.clone());
                    confirmed.unsure.push(Unsure::why(path, &unread));
                    continue;
                }
                _ if in_grace => {
                    waiting.push(path.clone());
                    confirmed.unsure.push(Unsure::why(
                        path,
                        "it went missing less than the rename grace ago, so its removal stays paused for a later confirm or scan to decide",
                    ));
                    continue;
                }
                Ok(false) if let Some(mut away) = away => {
                    waiting.push(path.clone());
                    away.reason.push_str(
                        ", so its removal waits for a later confirm or scan that can read its place",
                    );
                    confirmed.unsure.push(Unsure::held(path, &away));
                    continue;
                }
                Err(error) if unseen => {
                    waiting.push(path.clone());
                    confirmed.unsure.push(Unsure::why(
                        path,
                        format!(
                            "its path cannot be checked ({error}), and no scan that read it has found it missing for the rename grace, so its removal stays paused for a later confirm or scan to decide"
                        ),
                    ));
                    continue;
                }
                Err(error) => state::Unsure::why(format!("its path cannot be checked ({error})")),
                Ok(false) => match since {
                    Some((_, Some(unsure))) => unsure.clone(),
                    Some(_) => {
                        missing.push((path.clone(), item_id.clone()));
                        continue;
                    }
                    None => continue,
                },
            };
            let conn = self.core.conn()?;
            let tx = conn.unchecked_transaction()?;
            state::journal_missing(&tx, path, item_id)?;
            let held = Unsure::held(path, &unsure);
            state::journal_keep(&tx, path, item_id, Some(&state::Kept::Unsure(unsure)))?;
            tx.commit()?;
            drop(conn);
            confirmed.unsure.push(held);
        }
        let peers = self.peers();
        let sweep = Sweep::default();
        self.decide_changed(&missing, settings, &sweep)?;
        for (path, item_id) in &missing {
            match self.let_go_missing(
                path,
                item_id,
                settings,
                &peers,
                &sweep,
                super::scan::Letting::Confirmed,
            )? {
                Missing::Moved => confirmed.moved += 1,
                Missing::Arriving | Missing::Changed(_) => {}
                Missing::Unsure(reason) => confirmed.unsure.push(Unsure::why(path, reason)),
                Missing::Deleted => confirmed.deleted += 1,
                Missing::Gone | Missing::Carried | Missing::BoundAt(_) | Missing::Unwalked => {}
            }
        }
        Ok(waiting)
    }

    /// Lets every new file of the next scan on this open become an item, whatever its number, for a push no person is at (`folders push --confirm-additions`). Kept in memory.
    pub fn allow_additions(&self) -> Result<()> {
        self.refuse_if_gone()?;
        self.every_addition
            .store(true, std::sync::atomic::Ordering::Release);
        Ok(())
    }

    pub fn restore(&self) -> Result<Restored> {
        self.refuse_if_gone()?;
        self.refuse_while_stopped()?;
        self.refuse_while_waiting()?;
        self.read_own_writes()?;
        let settings = self.settings()?;
        let mut missing = {
            let conn = self.core.conn()?;
            let mut missing = state::paused(&conn, state::Removal::Disk)?;
            // Asked for back, so what a confirm left waits again should this stop half way.
            state::set_paused(&conn, state::Removal::Disk, &missing)?;
            state::set_paused(
                &conn,
                state::Removal::Pull,
                &state::paused(&conn, state::Removal::Pull)?,
            )?;
            // A restore or keep that failed or stopped before its pull wrote them left these marked.
            for bound in state::every_bound(&conn)? {
                if bound.content_hash == PUT_BACK && !missing.contains(&bound.path) {
                    missing.push(bound.path);
                }
            }
            missing
        };
        // Before the scan, which would take a file edited while its item is in the bin as a new item.
        let pull = state::paused(&*self.core.conn()?, state::Removal::Pull)?;
        let mut restored = 0;
        for path in &pull {
            let Some(row) = state::bound_at(&*self.core.conn()?, path)? else {
                continue;
            };
            // The ordinary read excludes the bin, but restoring a paused removal must still find the trashed row.
            let Some(item) = crate::store::items_by_ids(
                &*self.core.conn()?,
                std::slice::from_ref(&row.item_id),
            )?
            .pop() else {
                continue;
            };
            if settings.holds_state(item.state) {
                continue;
            }
            let state = if item.state == ItemState::Trashed {
                ItemState::Active
            } else if let Some(held) = [ItemState::Active, ItemState::Archived]
                .into_iter()
                .find(|state| settings.holds_state(*state))
            {
                held
            } else {
                continue;
            };
            #[cfg(debug_assertions)]
            crate::fault::hold(|| format!("folder-restore-decided:{}", item.id));
            match self
                .core
                .transition_item_from(&item.id, state, Some(item.state))
            {
                Err(error) if state_conflict(&error) => {}
                other => {
                    other?;
                    restored += 1;
                }
            }
        }
        // folder-guards/restore-reads-first
        let mut unsure = Vec::new();
        if !missing.is_empty() {
            let scanned = self.scan_holding_missing()?;
            let unread = (!scanned.swept).then(|| unread_reason(&scanned));
            (missing, unsure) = self.still_missing(missing, unread.as_deref())?;
        }
        let peers = self.peers();
        let catalog = crate::catalog::load(&*self.core.conn()?)?;
        let members = self.members(&settings)?;
        let attachments = self.written_with_documents(&settings, &members, &missing)?;
        let mut marked = Vec::new();
        let mut moved = Vec::new();
        for path in &missing {
            let (bound, item) = {
                let conn = self.core.conn()?;
                let Some(bound) = state::bound_at(&conn, path)? else {
                    continue;
                };
                let item = crate::store::items_by_ids(&conn, std::slice::from_ref(&bound.item_id))?
                    .pop()
                    .filter(|item| settings.holds_state(item.state));
                (bound, item)
            };
            let Some(item) = item else {
                // Before the binding goes, so a failure leaves it for the next pass.
                self.end_placement(&bound.item_id, path)?;
                let conn = self.core.conn()?;
                state::journal_clear(&conn, path, &bound.item_id)?;
                state::unbind(&conn, path)?;
                continue;
            };
            let member = members.contains(&bound.item_id);
            if !member && !attachments.contains(&bound.item_id) {
                continue;
            }
            // folder-guards/restore-moved-elsewhere
            if bound.content_hash != PUT_BACK {
                let file_item = super::bytes_of(&item, &catalog).is_some();
                // Known as refused, so a file that moved with a refused change is waited for, and its binding kept.
                let refused = super::drain::left_refused(&*self.core.conn()?, &bound)?.is_some();
                let lost = Lost {
                    refused,
                    ..Lost::from(&bound)
                };
                let look = peers.moved_to(&lost, member, file_item, Among::Every);
                let arriving = matches!(look, Look::Arriving);
                if let Some(taker) = peers.taker(&lost, file_item, arriving) {
                    moved.push(Unsure::why(
                        path,
                        format!(
                            "it moved to the folder {}, and is written here once that folder has taken it",
                            taker.display()
                        ),
                    ));
                    let conn = self.core.conn()?;
                    if arriving || refused {
                        state::journal_missing(&conn, path, &bound.item_id)?;
                        let kept = Some(&state::Kept::Arriving);
                        state::journal_keep(&conn, path, &bound.item_id, kept)?;
                    } else {
                        // Let go as a scan does, since a file the journal keeps counts toward the next large removal. The pull leaves it out by its ID.
                        Self::unbind_item_at(&conn, path, &bound.item_id)?;
                    }
                    continue;
                }
            }
            let conn = self.core.conn()?;
            state::journal_clear(&conn, path, &bound.item_id)?;
            marked.push((path, bound.item_id.clone()));
            #[cfg(debug_assertions)]
            if crate::fault::named("put-back-mark-crash") == Some(marked.len().to_string()) {
                eprintln!("crashing between two marks as MARFA_TEST_FAULT asks");
                std::process::abort();
            }
            state::bind(
                &conn,
                &state::Bound {
                    content_hash: PUT_BACK.into(),
                    ..bound
                },
            )?;
        }
        {
            let conn = self.core.conn()?;
            let left: Vec<String> = unsure.iter().map(|file| file.path.clone()).collect();
            state::set_paused(&conn, state::Removal::Disk, &left)?;
            state::set_paused(&conn, state::Removal::Pull, &[])?;
        }
        let pull = self.pull_putting_back()?;
        let mut not_written_back = Vec::new();
        for (path, item_id) in &marked {
            if self.settle_put_back(path, item_id)? {
                continue;
            }
            not_written_back.push(
                flagged_for(&pull.flagged, item_id, path).unwrap_or_else(|| Flagged {
                    path: (*path).clone(),
                    flag: "unwritten",
                    reason: "the pull did not write it".into(),
                    item: Some(item_id.clone()),
                    over_limit: false,
                }),
            );
        }
        Ok(Restored {
            put_back: marked.len() - not_written_back.len(),
            not_written_back,
            moved,
            unsure,
            restored,
            pull,
        })
    }

    // Of the `paths`, those no file is back for, at the path or under the name a scan bound it to, and apart from them those that may be back in what the scan left `unread`.
    fn still_missing(
        &self,
        paths: Vec<String>,
        unread: Option<&str>,
    ) -> Result<(Vec<String>, Vec<Unsure>)> {
        let (mut missing, mut unsure) = (Vec::new(), Vec::new());
        for path in paths {
            let Some(bound) = state::bound_at(&*self.core.conn()?, &path)? else {
                continue;
            };
            if bound.content_hash == PUT_BACK {
                missing.push(path);
            } else if !matches!(self.file_at(&self.root.join(&path)), Ok(true)) {
                match unread {
                    Some(reason) => unsure.push(Unsure::why(path, reason)),
                    None => missing.push(path),
                }
            }
        }
        Ok((missing, unsure))
    }

    /// Pulls again for the files a restore or a keep left in `not_written_back`, and says which it wrote.
    pub fn write_back_rest(&self, left: &[Flagged]) -> Result<WrittenBack> {
        let pull = self.pull()?;
        let (mut written, mut still) = (Vec::new(), Vec::new());
        for file in left {
            let bound = match &file.item {
                Some(item) => state::every_bound_to_item(&*self.core.conn()?, item)?,
                None => Vec::new(),
            };
            if bound.iter().any(|bound| bound.content_hash != PUT_BACK) {
                written.push(file.path.clone());
            } else {
                let item = file.item.as_deref().unwrap_or_default();
                still.push(
                    flagged_for(&pull.flagged, item, &file.path).unwrap_or_else(|| file.clone()),
                );
            }
        }
        Ok(WrittenBack {
            written,
            left: still,
            pull,
        })
    }

    // A failed or stopped pull leaves the files marked: the scan holds them, and the next pull writes them.
    pub(super) fn pull_putting_back(&self) -> Result<PullReport> {
        #[cfg(debug_assertions)]
        {
            if crate::fault::named("put-back-pull-crash").is_some() {
                eprintln!("crashing before the put-back pull as MARFA_TEST_FAULT asks");
                std::process::abort();
            }
            if crate::fault::named("put-back-pull").is_some() {
                return Err(crate::CoreError::Store("put-back-pull".into()));
            }
        }
        self.pull()
    }

    // Whether a pull wrote the marked file; if not, its row is unbound, and a later pull writes it as any unbound item.
    pub(super) fn settle_put_back(&self, path: &str, item_id: &str) -> Result<bool> {
        let conn = self.core.conn()?;
        // A file at the path proves nothing, since it can be somebody else's: written only where the binding holds the bytes the pull wrote.
        if state::every_bound_to_item(&conn, item_id)?
            .iter()
            .any(|bound| bound.content_hash != PUT_BACK)
        {
            return Ok(true);
        }
        if state::bound_at(&conn, path)?
            .is_some_and(|bound| bound.item_id == item_id && bound.content_hash == PUT_BACK)
        {
            state::unbind(&conn, path)?;
        }
        Ok(false)
    }
}

fn unread_reason(scanned: &super::ScanReport) -> String {
    match scanned
        .directories
        .iter()
        .find(|dir| matches!(dir.flag, "gone" | "unreadable"))
    {
        Some(dir) if dir.path.is_empty() => {
            "the folder could not be read, so it may be there under another name".into()
        }
        Some(dir) => format!(
            "`{}` could not be read, so it may be there under another name",
            dir.path
        ),
        None => "a file in the folder could not be read, so it may be that file".into(),
    }
}

pub(super) fn flagged_for(flagged: &[Flagged], item_id: &str, path: &str) -> Option<Flagged> {
    flagged
        .iter()
        .find(|file| file.item.as_deref() == Some(item_id))
        .or_else(|| {
            flagged
                .iter()
                .find(|file| file.item.is_none() && file.path == path)
        })
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::super::registry;
    use super::super::test_support::{
        answering, carried_by, deletes_queued, folder_with, landed, past_the_grace, settled_under,
    };
    #[cfg(debug_assertions)]
    use super::super::test_support::{state_held, transitions_queued, trashed_elsewhere};
    use super::*;

    struct Paused {
        dir: tempfile::TempDir,
        away: tempfile::TempDir,
        folder: Folder,
        items: Vec<String>,
    }

    fn paused_over(id: &str, names: &[&str]) -> Paused {
        paused_over_query(id, names, serde_json::json!({}))
    }

    fn paused_over_query(id: &str, names: &[&str], query: serde_json::Value) -> Paused {
        let (dir, folder) = folder_with(
            id,
            serde_json::json!({
                "query": query,
                "removal_threshold": { "files": 0, "fraction": 0.0, "ceiling": 0 }
            }),
            None,
        );
        for name in names {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, format!("{name} words\n")).unwrap();
        }
        assert_eq!(folder.scan().unwrap().created, names.len());
        let items = names.iter().map(|name| landed(&folder, name)).collect();
        folder.pull().unwrap();
        let away = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        for name in names {
            std::fs::rename(
                dir.path().join(name),
                away.path().join(name.replace('/', "-")),
            )
            .unwrap();
        }
        let paused = folder.scan().unwrap();
        assert_eq!(paused.paused, names.len(), "{paused:?}");
        for name in names {
            past_the_grace(&folder, name);
        }
        Paused {
            dir,
            away,
            folder,
            items,
        }
    }

    impl Paused {
        fn back(&self, name: &str, to: &str) {
            std::fs::rename(
                self.away.path().join(name.replace('/', "-")),
                self.dir.path().join(to),
            )
            .unwrap();
        }
    }

    fn bound_item(folder: &Folder, path: &str) -> Option<String> {
        state::bound_at(&folder.core.conn().unwrap(), path)
            .unwrap()
            .map(|bound| bound.item_id)
    }

    #[test]
    fn a_confirmed_removal_lets_go_of_a_file_gone_under_every_name() {
        let (_, _registry) = registry::tests::own_registry();
        let paused = paused_over("01a00000-0000-7000-8000-00000000c601", &["original.md"]);
        let folder = &paused.folder;
        let confirmed = folder.confirm(ConfirmKind::Every, None).unwrap();
        assert_eq!(confirmed.deleted, 1, "{confirmed:?}");
        assert_eq!(deletes_queued(folder).len(), 1);
        assert_eq!(bound_item(folder, "original.md"), None);
    }

    #[test]
    fn a_confirmed_removal_keeps_the_item_of_a_file_back_under_another_name() {
        let (_, _registry) = registry::tests::own_registry();
        let paused = paused_over("01a00000-0000-7000-8000-00000000c602", &["original.md"]);
        paused.back("original.md", "moved.md");
        let Paused { folder, items, .. } = &paused;
        let confirmed = folder.confirm(ConfirmKind::Every, None).unwrap();
        assert_eq!(confirmed.deleted, 0, "{confirmed:?}");
        assert!(confirmed.unsure.is_empty(), "{confirmed:?}");
        assert!(deletes_queued(folder).is_empty(), "a delete was queued");
        assert_eq!(bound_item(folder, "moved.md").as_ref(), Some(&items[0]));
        assert_eq!(bound_item(folder, "original.md"), None);
        let after = folder.scan().unwrap();
        assert_eq!(
            (after.created, after.deleted, after.paused),
            (0, 0, 0),
            "{after:?}"
        );
        assert!(deletes_queued(folder).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_confirmed_removal_holds_a_file_whose_directory_cannot_be_read_as_unsure() {
        let (_, _registry) = registry::tests::own_registry();
        let paused = paused_over(
            "01a00000-0000-7000-8000-00000000c603",
            &["sub/original.md", "gone.md"],
        );
        paused.back("sub/original.md", "sub/original.md");
        let Paused {
            dir, folder, items, ..
        } = &paused;
        let sealed = crate::test_folders::locked(dir.path().join("sub"), 0o000);
        let confirmed = folder.confirm(ConfirmKind::Every, None).unwrap();
        assert_eq!(confirmed.deleted, 0, "{confirmed:?}");
        let mut unsure: Vec<&str> = confirmed
            .unsure
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        unsure.sort_unstable();
        assert_eq!(unsure, ["gone.md", "sub/original.md"], "{confirmed:?}");
        assert!(
            confirmed
                .unsure
                .iter()
                .any(|file| file.path == "gone.md"
                    && file.reason.contains("`sub` could not be read")),
            "{confirmed:?}"
        );
        assert!(deletes_queued(folder).is_empty(), "a delete was queued");
        drop(sealed);
        assert_eq!(
            bound_item(folder, "sub/original.md").as_ref(),
            Some(&items[0])
        );
        let again = folder.scan().unwrap();
        assert_eq!(again.paused, 1, "{again:?}");
        let confirmed = folder.confirm(ConfirmKind::Every, None).unwrap();
        assert_eq!(confirmed.deleted, 1, "{confirmed:?}");
        assert_eq!(deletes_queued(folder).len(), 1);
        assert_eq!(bound_item(folder, "gone.md"), None);
        assert_eq!(
            bound_item(folder, "sub/original.md").as_ref(),
            Some(&items[0])
        );
    }

    fn held_as(folder: &Folder, path: &str) -> Option<(&'static str, Option<&'static str>)> {
        folder
            .status()
            .unwrap()
            .files
            .into_iter()
            .find(|file| file.path == path)
            .map(|file| (file.status, file.flag))
    }

    fn held_files(folder: &Folder) -> Option<u64> {
        folder.health_observe(true, false, None, None, false);
        folder
            .observed_health()
            .unwrap()
            .problems
            .iter()
            .find(|problem| problem.code == super::super::health::Code::HeldFile)
            .map(|problem| problem.count)
    }

    fn trashed_by_person(folder: &Folder, path: &str) {
        let settled = folder
            .settle_held(&[path.to_string()], super::super::Settle::Trash)
            .unwrap();
        assert_eq!(settled.trashed, [path], "{settled:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_confirmed_removal_held_while_another_folder_cannot_be_read_stays_a_held_file() {
        let (_, _registry) = registry::tests::own_registry();
        let (other, peer) = folder_with(
            "01a00000-0000-7000-8000-00000000c6b2",
            serde_json::json!({ "query": {} }),
            None,
        );
        peer.scan().unwrap();
        let paused = paused_over("01a00000-0000-7000-8000-00000000c6b1", &["gone.md"]);
        let folder = &paused.folder;
        assert_eq!(
            held_as(folder, "gone.md").map(|(_, flag)| flag),
            Some(Some("removal"))
        );
        {
            let _sealed = crate::test_folders::locked(other.path(), 0o000);
            let confirmed = folder.confirm(ConfirmKind::Every, None).unwrap();
            assert_eq!(confirmed.deleted, 0, "{confirmed:?}");
            let unsure: Vec<&str> = confirmed
                .unsure
                .iter()
                .map(|file| file.path.as_str())
                .collect();
            assert_eq!(unsure, ["gone.md"], "{confirmed:?}");
            assert!(deletes_queued(folder).is_empty(), "a delete was queued");
            assert_eq!(
                held_as(folder, "gone.md"),
                Some(("held", Some("unsure"))),
                "a removal confirmed while another folder cannot be read reads as a delete waiting to be sent"
            );
            assert_eq!(held_files(folder), Some(1));
        }
        let read = folder.scan().unwrap();
        assert_eq!((read.paused, read.deleted), (0, 0), "{read:?}");
        assert_eq!(held_as(folder, "gone.md"), Some(("held", Some("unsure"))));
        assert!(deletes_queued(folder).is_empty(), "a delete was queued");
        // The witness: the person's trash sends the delete the hold kept.
        trashed_by_person(folder, "gone.md");
        assert_eq!(deletes_queued(folder).len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_removal_confirmed_while_another_directory_cannot_be_read_stays_paused_in_view() {
        let (_, _registry) = registry::tests::own_registry();
        let paused = paused_over(
            "01a00000-0000-7000-8000-00000000c6b3",
            &["sub/original.md", "gone.md"],
        );
        paused.back("sub/original.md", "sub/original.md");
        let folder = &paused.folder;
        let _sealed = crate::test_folders::locked(paused.dir.path().join("sub"), 0o000);
        let confirmed = folder.confirm(ConfirmKind::Every, None).unwrap();
        assert!(
            confirmed.unsure.iter().any(|file| file.path == "gone.md"),
            "{confirmed:?}"
        );
        assert_eq!(
            held_as(folder, "gone.md").map(|(_, flag)| flag),
            Some(Some("removal")),
            "a removal the confirm could not decide dropped out of view"
        );
        let held: Vec<String> = folder
            .held_files()
            .unwrap()
            .into_iter()
            .map(|file| file.path)
            .collect();
        assert_eq!(held, ["sub/original.md"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_confirmed_removal_whose_own_parent_cannot_be_read_stays_a_held_file() {
        let (_, _registry) = registry::tests::own_registry();
        let paused = paused_over(
            "01a00000-0000-7000-8000-00000000c6b4",
            &["sub/kept.md", "sub/gone.md"],
        );
        paused.back("sub/kept.md", "sub/kept.md");
        let folder = &paused.folder;
        {
            let _sealed = crate::test_folders::locked(paused.dir.path().join("sub"), 0o000);
            let confirmed = folder.confirm(ConfirmKind::Every, None).unwrap();
            assert_eq!(confirmed.deleted, 0, "{confirmed:?}");
            assert!(
                confirmed
                    .unsure
                    .iter()
                    .any(|file| file.path == "sub/gone.md"),
                "{confirmed:?}"
            );
            assert!(deletes_queued(folder).is_empty(), "a delete was queued");
            assert_eq!(
                held_as(folder, "sub/gone.md"),
                Some(("held", Some("unsure"))),
                "a confirmed removal under a directory that cannot be read reads as unreached"
            );
            let unread = folder.scan().unwrap();
            assert!(unread.trashed.is_empty(), "{unread:?}");
            assert_eq!(
                held_as(folder, "sub/gone.md"),
                Some(("held", Some("unsure"))),
                "a scan that could not read the directory let go of the confirmed hold"
            );
            assert_eq!(held_files(folder), Some(2));
            assert!(deletes_queued(folder).is_empty(), "a delete was queued");
        }
        assert_eq!(
            held_as(folder, "sub/gone.md"),
            Some(("held", Some("unsure")))
        );
        assert_eq!(held_files(folder), Some(1));
        assert!(deletes_queued(folder).is_empty(), "a delete was queued");
        let read = folder.scan().unwrap();
        assert_eq!((read.paused, read.deleted), (0, 0), "{read:?}");
        assert!(deletes_queued(folder).is_empty(), "a delete was queued");
        // The witness: the person's trash sends the delete the hold kept.
        trashed_by_person(folder, "sub/gone.md");
        assert_eq!(deletes_queued(folder).len(), 1);
    }

    #[test]
    fn a_confirmed_removal_keeps_the_item_of_a_file_back_under_a_name_another_file_holds() {
        let (_, _registry) = registry::tests::own_registry();
        let paused = paused_over(
            "01a00000-0000-7000-8000-00000000c607",
            &["original.md", "gone.md"],
        );
        if !super::super::test_support::keeps_case_apart(paused.dir.path()) {
            eprintln!("skipped: the temporary folder reads names in either case as one");
            return;
        }
        std::fs::write(paused.dir.path().join("Q.md"), "a new note\n").unwrap();
        paused.back("original.md", "q.md");
        let Paused { folder, items, .. } = &paused;
        let confirmed = folder.confirm(ConfirmKind::Every, None).unwrap();
        // The witness: the file gone under every name is let go.
        assert_eq!(confirmed.deleted, 1, "{confirmed:?}");
        assert_eq!(deletes_queued(folder).len(), 1);
        assert_eq!(bound_item(folder, "gone.md"), None);
        assert_eq!(
            carried_by(folder, &items[0]),
            Some(("original.md".into(), "q.md".into()))
        );
        let status = folder.status().unwrap();
        let held = status.files.iter().find(|file| file.path == "q.md");
        assert_eq!(
            held.and_then(|file| file.item_id.as_ref()),
            Some(&items[0]),
            "{status:?}"
        );
        let again = folder.scan().unwrap();
        assert_eq!((again.deleted, again.paused), (0, 0), "{again:?}");
        std::fs::remove_file(paused.dir.path().join("Q.md")).unwrap();
        folder.scan().unwrap();
        assert_eq!(bound_item(folder, "q.md").as_ref(), Some(&items[0]));
        assert_eq!(deletes_queued(folder).len(), 1);
    }

    #[test]
    fn a_confirmed_removal_keeps_the_item_of_a_file_back_under_a_name_the_folder_does_not_send() {
        let (_, _registry) = registry::tests::own_registry();
        let paused = paused_over_query(
            "01a00000-0000-7000-8000-00000000c608",
            &["original.md", "gone.md"],
            serde_json::json!({ "types": ["core.note"] }),
        );
        paused.back("original.md", "original.bin");
        let Paused { folder, items, .. } = &paused;
        let confirmed = folder.confirm(ConfirmKind::Every, None).unwrap();
        assert_eq!(confirmed.deleted, 1, "{confirmed:?}");
        assert_eq!(deletes_queued(folder).len(), 1);
        assert_eq!(
            carried_by(folder, &items[0]),
            Some(("original.md".into(), "original.bin".into()))
        );
        let status = folder.status().unwrap();
        let skipped = status.files.iter().find(|file| file.path == "original.bin");
        assert_eq!(
            skipped.and_then(|file| file.item_id.as_ref()),
            Some(&items[0]),
            "{status:?}"
        );
        assert!(
            !status.files.iter().any(|file| file.path == "original.md"),
            "{status:?}"
        );
        let pulled = folder.pull().unwrap();
        assert!(
            !paused.dir.path().join("original.md").exists(),
            "{pulled:?}"
        );
        std::fs::remove_file(paused.dir.path().join("original.bin")).unwrap();
        assert_eq!(folder.scan().unwrap().paused, 1);
        past_the_grace(folder, "original.md");
        assert_eq!(folder.confirm(ConfirmKind::Every, None).unwrap().deleted, 1);
        assert_eq!(deletes_queued(folder).len(), 2);
    }

    #[test]
    fn a_sweep_keeps_the_item_of_a_file_moved_to_a_name_the_folder_does_not_send() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_with(
            "01a00000-0000-7000-8000-00000000c609",
            serde_json::json!({ "query": { "types": ["core.note"] } }),
            None,
        );
        std::fs::write(dir.path().join("note.md"), "words\n").unwrap();
        std::fs::write(dir.path().join("gone.md"), "more words\n").unwrap();
        assert_eq!(folder.scan().unwrap().created, 2);
        let item = landed(&folder, "note.md");
        landed(&folder, "gone.md");
        folder.pull().unwrap();
        std::fs::rename(dir.path().join("note.md"), dir.path().join("note.bin")).unwrap();
        std::fs::remove_file(dir.path().join("gone.md")).unwrap();
        let first = folder.scan().unwrap();
        assert_eq!(
            (first.missing, first.carried, first.unreached),
            (1, 1, 0),
            "{first:?}"
        );
        past_the_grace(&folder, "gone.md");
        let swept = folder.scan().unwrap();
        // The witness: the file gone under every name is let go.
        assert_eq!(swept.trashed, ["gone.md"], "{swept:?}");
        assert_eq!(deletes_queued(&folder).len(), 1);
        assert_eq!(
            carried_by(&folder, &item),
            Some(("note.md".into(), "note.bin".into()))
        );
    }

    #[cfg(all(unix, debug_assertions))]
    #[test]
    fn a_sweep_holds_a_file_whose_path_cannot_be_checked_as_it_decides_as_unsure() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_with(
            "01a00000-0000-7000-8000-00000000c610",
            serde_json::json!({ "query": {} }),
            None,
        );
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub/note.md"), "words\n").unwrap();
        assert_eq!(folder.scan().unwrap().created, 1);
        let id = landed(&folder, "sub/note.md");
        folder.pull().unwrap();
        std::fs::remove_file(dir.path().join("sub/note.md")).unwrap();
        assert_eq!(folder.scan().unwrap().missing, 1);
        past_the_grace(&folder, "sub/note.md");
        let point = &format!("folder-sweep-decided:{id}");
        crate::fault::arm(point);
        let sealed = std::sync::Mutex::new(None);
        let swept = std::thread::scope(|scope| {
            let sealing = scope.spawn(|| {
                let waited = std::time::Instant::now();
                while crate::fault::waiting(point) == 0 {
                    if waited.elapsed() > std::time::Duration::from_secs(10) {
                        crate::fault::release(point);
                        panic!("the sweep never decided");
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                *sealed.lock().unwrap() =
                    Some(crate::test_folders::locked(dir.path().join("sub"), 0o000));
                crate::fault::release(point);
            });
            let swept = folder.scan();
            sealing.join().unwrap();
            swept
        })
        .unwrap();
        assert!(swept.trashed.is_empty(), "{swept:?}");
        assert!(deletes_queued(&folder).is_empty(), "a delete was queued");
        assert!(
            swept
                .unsure
                .iter()
                .any(|file| file.path == "sub/note.md" && file.reason.contains("cannot be checked")),
            "{swept:?}"
        );
        drop(sealed.lock().unwrap().take());
        let again = folder.scan().unwrap();
        assert!(
            again.trashed.is_empty(),
            "a held delete was sent unasked: {again:?}"
        );
        // The witness: the person's trash of it sends the delete.
        let settled = folder
            .settle_held(&["sub/note.md".into()], super::super::Settle::Trash)
            .unwrap();
        assert_eq!(settled.trashed, ["sub/note.md"], "{settled:?}");
        assert_eq!(deletes_queued(&folder).len(), 1);
    }

    fn carried_note(id: &str) -> (tempfile::TempDir, Folder, String) {
        let (dir, folder) = folder_with(
            id,
            serde_json::json!({ "query": { "types": ["core.note"] } }),
            None,
        );
        std::fs::write(dir.path().join("note.md"), "the original words\n").unwrap();
        assert_eq!(folder.scan().unwrap().created, 1);
        let item = landed(&folder, "note.md");
        folder.pull().unwrap();
        std::fs::rename(dir.path().join("note.md"), dir.path().join("note.bin")).unwrap();
        let moved = folder.scan().unwrap();
        assert_eq!((moved.missing, moved.deleted), (0, 0), "{moved:?}");
        (dir, folder, item)
    }

    fn updates_queued(folder: &Folder, item: &str) -> usize {
        folder
            .core
            .queue()
            .unwrap()
            .iter()
            .filter(|write| {
                write.kind == crate::model::WriteKind::UpdateItem
                    && write.item_id.as_deref() == Some(item)
            })
            .count()
    }

    fn items_deleted(folder: &Folder) -> Vec<String> {
        folder
            .core
            .queue()
            .unwrap()
            .into_iter()
            .filter(|write| write.kind == crate::model::WriteKind::DeleteItem)
            .filter_map(|write| write.item_id)
            .collect()
    }

    fn bound_note(id: &str) -> (tempfile::TempDir, Folder, String) {
        let (dir, folder) = folder_with(
            id,
            serde_json::json!({ "query": { "types": ["core.note"] } }),
            None,
        );
        std::fs::write(dir.path().join("note.md"), "the original words\n").unwrap();
        assert_eq!(folder.scan().unwrap().created, 1);
        let item = landed(&folder, "note.md");
        folder.pull().unwrap();
        (dir, folder, item)
    }

    fn saved_with_backup(dir: &std::path::Path, name: &str, bytes: &str) {
        std::fs::rename(dir.join(name), dir.join(format!("{name}.bak"))).unwrap();
        std::fs::write(dir.join(name), bytes).unwrap();
    }

    fn nothing_held(scanned: &super::super::ScanReport) -> bool {
        scanned.carried == 0 && !scanned.flagged.iter().any(|file| file.flag == "waiting")
    }

    #[test]
    fn each_save_that_keeps_a_backup_by_renaming_is_sent_as_the_items_edit() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder, item) = bound_note("01a00000-0000-7000-8000-00000000c620");
        for save in 1..=3 {
            saved_with_backup(dir.path(), "note.md", &format!("save {save}\n"));
            let scanned = folder.scan().unwrap();
            assert_eq!((scanned.created, scanned.updated), (0, 1), "{scanned:?}");
            assert!(nothing_held(&scanned), "{scanned:?}");
            assert_eq!(updates_queued(&folder, &item), save);
            assert!(
                state::journaled(&folder.core.conn().unwrap())
                    .unwrap()
                    .is_empty()
            );
        }
        assert_eq!(bound_item(&folder, "note.md"), Some(item.clone()));
        let status = folder.status().unwrap();
        assert!(
            status.files.iter().any(|file| file.path == "note.md"
                && file.item_id.as_deref() == Some(item.as_str())
                && file.flag.is_none()),
            "{status:?}"
        );
        // The witness: a file of another name carries the item, and a new file at its path is another note.
        std::fs::rename(dir.path().join("note.md"), dir.path().join("note.bin")).unwrap();
        std::fs::write(dir.path().join("note.md"), "a different note altogether\n").unwrap();
        let carried = folder.scan().unwrap();
        assert_eq!((carried.created, carried.updated), (1, 0), "{carried:?}");
        assert_eq!(
            carried_by(&folder, &item),
            Some(("note.md".into(), "note.bin".into()))
        );
        assert!(items_deleted(&folder).is_empty());
    }

    #[test]
    fn each_save_in_place_after_a_backup_made_once_by_renaming_is_sent() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder, item) = bound_note("01a00000-0000-7000-8000-00000000c621");
        for suffix in ["orig", "old"] {
            std::fs::copy(
                dir.path().join("note.md"),
                dir.path().join(format!("note.md.{suffix}")),
            )
            .unwrap();
        }
        saved_with_backup(dir.path(), "note.md", "saved once with a backup\n");
        assert_eq!(folder.scan().unwrap().updated, 1);
        for save in 1..=2 {
            std::fs::write(
                dir.path().join("note.md"),
                format!("saved in place {save}\n"),
            )
            .unwrap();
            let scanned = folder.scan().unwrap();
            assert_eq!((scanned.created, scanned.updated), (0, 1), "{scanned:?}");
            assert!(nothing_held(&scanned), "{scanned:?}");
            assert_eq!(updates_queued(&folder, &item), save + 1);
        }
        assert!(items_deleted(&folder).is_empty());
    }

    #[test]
    fn a_file_moved_to_its_backup_name_with_nothing_at_its_path_is_missing() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder, item) = bound_note("01a00000-0000-7000-8000-00000000c622");
        std::fs::rename(dir.path().join("note.md"), dir.path().join("note.md.bak")).unwrap();
        let moved = folder.scan().unwrap();
        assert_eq!((moved.missing, moved.carried), (1, 0), "{moved:?}");
        assert_eq!(super::super::test_support::kept(&folder, "note.md"), None);
        past_the_grace(&folder, "note.md");
        let swept = folder.scan().unwrap();
        assert_eq!(swept.trashed, ["note.md"], "{swept:?}");
        assert_eq!(items_deleted(&folder), [item]);
    }

    fn saved_atomically(dir: &std::path::Path, name: &str, bytes: &str) {
        let temporary = dir.join(format!("{name}.tmp"));
        std::fs::write(&temporary, bytes).unwrap();
        std::fs::rename(temporary, dir.join(name)).unwrap();
    }

    #[test]
    fn a_carried_item_is_kept_while_its_carrier_is_saved_atomically() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder, item) = carried_note("01a00000-0000-7000-8000-00000000c61f");
        saved_atomically(dir.path(), "note.bin", "the original words, saved again\n");
        let scanned = folder.scan().unwrap();
        assert_eq!(scanned.missing, 0, "{scanned:?}");
        assert_eq!(
            carried_by(&folder, &item),
            Some(("note.md".into(), "note.bin".into()))
        );
        let swept = folder.scan().unwrap();
        assert_eq!((swept.missing, swept.deleted), (0, 0), "{swept:?}");
        assert!(
            items_deleted(&folder).is_empty(),
            "the carried item was trashed"
        );
        assert!(folder.core.get(&item).unwrap().is_some());
    }

    #[test]
    fn a_carried_item_changed_elsewhere_is_written_back_once_its_file_is_gone() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder, item) = carried_note("01a00000-0000-7000-8000-00000000c61a");
        super::super::test_support::changed_elsewhere(&folder, &item, "changed elsewhere");
        std::fs::remove_file(dir.path().join("note.bin")).unwrap();
        folder.scan().unwrap();
        past_the_grace(&folder, "note.md");
        let swept = folder.scan().unwrap();
        assert!(
            items_deleted(&folder).is_empty(),
            "the changed item was trashed"
        );
        assert_eq!(swept.deleted, 0, "{swept:?}");
        let pulled = folder.pull().unwrap();
        let written = std::fs::read_to_string(dir.path().join("note.md")).unwrap();
        assert!(
            written.contains("changed elsewhere"),
            "{pulled:?} {written}"
        );
        // The witness: unchanged, the same item goes once its grace has run, on a computer with no other folder.
        let (_, _alone) = registry::tests::own_registry();
        let (dir, folder, item) = carried_note("01a00000-0000-7000-8000-00000000c61b");
        std::fs::remove_file(dir.path().join("note.bin")).unwrap();
        assert_eq!(folder.scan().unwrap().missing, 1);
        assert!(items_deleted(&folder).is_empty(), "inside the grace");
        past_the_grace(&folder, "note.md");
        folder.scan().unwrap();
        assert_eq!(items_deleted(&folder), [item]);
    }

    #[test]
    fn a_pull_names_the_file_that_carries_a_kept_item_and_counts_no_download() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder, item) = carried_note("01a00000-0000-7000-8000-00000000c612");
        let pulled = folder.pull().unwrap();
        assert!(!dir.path().join("note.md").exists(), "{pulled:?}");
        assert_eq!(pulled.unwritten, 0, "{pulled:?}");
        let flagged = pulled
            .flagged
            .iter()
            .find(|file| file.item.as_deref() == Some(item.as_str()));
        assert!(
            flagged.is_some_and(|file| file.flag == "carried" && file.reason.contains("note.bin")),
            "{pulled:?}"
        );
        folder.health_observe(true, true, Some(&pulled), None, false);
        let observed = folder.observed_health().unwrap();
        assert_eq!(observed.pending_downloads, 0, "{observed:?}");
        assert!(observed.problems.is_empty(), "{observed:?}");
        // The witness: an item whose file is gone under every name is a download its pull counts.
        std::fs::remove_file(dir.path().join("note.bin")).unwrap();
        let unwritten = super::super::PullReport {
            flagged: vec![Flagged {
                path: "note.md".into(),
                flag: "unwritten",
                reason: "a reason".into(),
                item: Some(item),
                over_limit: false,
            }],
            ..super::super::PullReport::default()
        };
        folder.health_observe(true, true, Some(&unwritten), None, false);
        assert_eq!(folder.observed_health().unwrap().pending_downloads, 1);
    }

    #[test]
    fn status_names_the_item_on_an_emptied_file_that_carries_it() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder, item) = carried_note("01a00000-0000-7000-8000-00000000c613");
        std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(dir.path().join("note.bin"))
            .unwrap();
        let scanned = folder.scan().unwrap();
        assert_eq!((scanned.missing, scanned.deleted), (0, 0), "{scanned:?}");
        let status = folder.status().unwrap();
        let carrier = status.files.iter().find(|file| file.path == "note.bin");
        assert_eq!(
            carrier.and_then(|file| file.item_id.as_ref()),
            Some(&item),
            "{status:?}"
        );
        assert!(
            !status.files.iter().any(|file| file.path == "note.md"),
            "{status:?}"
        );
        // The witness: gone under every name, the file waits for its delete.
        std::fs::remove_file(dir.path().join("note.bin")).unwrap();
        let unscanned = folder.status().unwrap();
        assert!(
            unscanned.files.iter().any(|file| file.path == "note.bin"
                && file.item_id.as_ref() == Some(&item)
                && file.flag == Some("carried")),
            "{unscanned:?}"
        );
        folder.scan().unwrap();
        let status = folder.status().unwrap();
        assert!(
            status.files.iter().any(|file| file.path == "note.md"
                && file.item_id.as_ref() == Some(&item)
                && file.status == "waiting"),
            "{status:?}"
        );
    }

    #[cfg(all(unix, debug_assertions))]
    #[test]
    fn a_sweep_that_cannot_read_a_file_held_for_its_name_journals_no_missing_file_and_says_why() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_with(
            "01a00000-0000-7000-8000-00000000c614",
            serde_json::json!({ "query": {} }),
            None,
        );
        if !super::super::test_support::keeps_case_apart(dir.path()) {
            eprintln!("skipped: the temporary folder reads names in either case as one");
            return;
        }
        std::fs::write(dir.path().join("Q.md"), "a note\n").unwrap();
        std::fs::write(dir.path().join("q.md"), "another note\n").unwrap();
        std::fs::write(dir.path().join("gone.md"), "words\n").unwrap();
        folder.scan().unwrap();
        let gone = landed(&folder, "gone.md");
        folder.pull().unwrap();
        let held = ["Q.md", "q.md"]
            .into_iter()
            .find(|name| bound_item(&folder, name).is_none())
            .expect("one of the two names is held");
        std::fs::remove_file(dir.path().join("gone.md")).unwrap();
        let point = "folder-sweep-carriers";
        crate::fault::arm(point);
        let sealed = std::sync::Mutex::new(None);
        let scanned = std::thread::scope(|scope| {
            let sealing = scope.spawn(|| {
                let waited = std::time::Instant::now();
                while crate::fault::waiting(point) == 0 {
                    if waited.elapsed() > std::time::Duration::from_secs(10) {
                        crate::fault::release(point);
                        panic!("the sweep never looked for carriers");
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                *sealed.lock().unwrap() =
                    Some(crate::test_folders::locked(dir.path().join(held), 0o000));
                crate::fault::release(point);
            });
            let scanned = folder.scan();
            sealing.join().unwrap();
            scanned
        })
        .unwrap();
        assert_eq!(scanned.missing, 0, "{scanned:?}");
        assert!(!scanned.swept, "{scanned:?}");
        assert!(
            state::journaled(&folder.core.conn().unwrap())
                .unwrap()
                .is_empty()
        );
        assert!(
            scanned.flagged.iter().any(|file| file.path == held
                && file.flag == "unreadable"
                && file.reason.contains("journals no missing file")),
            "{scanned:?}"
        );
        drop(sealed.lock().unwrap().take());
        // The witness: once the held file can be read, the file gone is journaled.
        let again = folder.scan().unwrap();
        assert_eq!(again.missing, 1, "{again:?}");
        assert_eq!(bound_item(&folder, "gone.md"), Some(gone));
    }

    #[test]
    fn a_confirmed_removal_under_a_raised_threshold_moves_the_files_found_in_another_folder_holds_those_alike_and_deletes_the_rest()
     {
        let (_, _registry) = registry::tests::own_registry();
        let names: Vec<String> = (0..15).map(|n| format!("note {n}.md")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let Paused {
            dir: _dir,
            away,
            folder,
            ..
        } = paused_over("01a00000-0000-7000-8000-00000000c604", &names);
        let (folder, _server) = answering(folder);
        let folder = &folder;
        let (other, _peer) = folder_with(
            "01a00000-0000-7000-8000-00000000c605",
            serde_json::json!({ "query": {} }),
            None,
        );
        for name in &names[..5] {
            std::fs::rename(away.path().join(name), other.path().join(name)).unwrap();
        }
        for name in &names[5..10] {
            std::fs::write(other.path().join(name), "words of its own\n").unwrap();
        }
        settled_under(
            folder,
            serde_json::json!({
                "query": {},
                "removal_threshold": { "files": 100, "fraction": 1.0 }
            }),
        );
        let confirmed = folder.confirm(ConfirmKind::Every, None).unwrap();
        assert_eq!(
            (confirmed.moved, confirmed.deleted),
            (5, 5),
            "{confirmed:?}"
        );
        assert_eq!(confirmed.unsure.len(), 5, "{confirmed:?}");
        assert!(
            confirmed.unsure.iter().all(|file| file
                .reason
                .contains(&*other.path().join(&file.path).to_string_lossy())),
            "{confirmed:?}"
        );
        assert_eq!(deletes_queued(folder).len(), 5);
        assert_eq!(folder.held_files().unwrap().len(), 5);
    }

    #[test]
    fn a_restore_leaves_a_note_only_to_a_folder_that_could_still_take_it() {
        type Arrange = fn(&Folder, &str, &str);
        let instance = |folder: &Folder, id: &str| {
            let conn = folder.core.conn().unwrap();
            crate::store::meta_set(&conn, crate::store::META_INSTANCE_ID, id).unwrap();
        };
        let cases: [(&str, &str, usize, Arrange); 4] = [
            ("c6d1", "one", 0, |peer, _, _| {
                peer.pause_sync().map(drop).unwrap()
            }),
            ("c6d2", "another", 1, |_, _, _| {}),
            ("c6d3", "one", 1, |peer, item, hash| {
                let answered = HashMap::from([("note.md", (item, hash))]);
                let conn = peer.core.conn().unwrap();
                state::set_unheld(&conn, &HashMap::new(), &["note.md"], &answered).unwrap();
            }),
            // Read as a new item, whose ID no pull has written into the file yet.
            ("c6d4", "one", 1, |peer, item, hash| {
                let answered = HashMap::from([("note.md", (item, hash))]);
                state::set_unheld(
                    &peer.core.conn().unwrap(),
                    &HashMap::new(),
                    &["note.md"],
                    &answered,
                )
                .unwrap();
                assert_eq!(peer.scan().unwrap().created, 1);
                peer.scan().unwrap();
                assert!(
                    state::unheld(&peer.core.conn().unwrap())
                        .unwrap()
                        .is_empty()
                );
            }),
        ];
        for (id, theirs, put_back, arrange) in cases {
            let (_, _registry) = registry::tests::own_registry();
            let id = format!("01a00000-0000-7000-8000-00000000{id}");
            let paused = paused_over(&id, &["note.md"]);
            let (other, peer) = folder_with(
                "01a00000-0000-7000-8000-00000000c6d9",
                serde_json::json!({ "query": {} }),
                None,
            );
            instance(&paused.folder, "one");
            instance(&peer, theirs);
            let moved = other.path().join("note.md");
            std::fs::rename(paused.away.path().join("note.md"), &moved).unwrap();
            let hash = state::hash(&std::fs::read(&moved).unwrap());
            arrange(&peer, &paused.items[0], &hash);
            let restored = paused.folder.restore().unwrap();
            assert_eq!(
                (restored.put_back, restored.moved.len()),
                (put_back, 1 - put_back),
                "{id}: {restored:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_confirmed_removal_holds_a_file_under_a_directory_now_a_symbolic_link() {
        let (_, _registry) = registry::tests::own_registry();
        let paused = paused_over("01a00000-0000-7000-8000-00000000c606", &["sub/original.md"]);
        let Paused {
            dir, away, folder, ..
        } = &paused;
        std::fs::remove_dir(dir.path().join("sub")).unwrap();
        std::fs::create_dir(away.path().join("sub")).unwrap();
        std::fs::rename(
            away.path().join("sub-original.md"),
            away.path().join("sub/original.md"),
        )
        .unwrap();
        std::os::unix::fs::symlink(away.path().join("sub"), dir.path().join("sub")).unwrap();
        let confirmed = folder.confirm(ConfirmKind::Every, None).unwrap();
        assert_eq!(confirmed.unsure.len(), 1, "{confirmed:?}");
        assert_eq!(confirmed.deleted, 0, "{confirmed:?}");
        assert!(deletes_queued(folder).is_empty());
        assert_eq!(folder.held_files().unwrap().len(), 1);
    }

    fn kept(folder: &Folder) -> String {
        let queued = folder.core.queue().unwrap().len();
        let conn = folder.core.conn().unwrap();
        format!(
            "{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{}",
            state::every_bound(&conn).unwrap(),
            state::journaled(&conn).unwrap(),
            state::paused(&conn, state::Removal::Disk).unwrap(),
            state::paused(&conn, state::Removal::Pull).unwrap(),
            state::paused_additions(&conn).unwrap(),
            queued,
        )
    }

    #[cfg(debug_assertions)]
    fn restore_while_changed(
        folder_id: &str,
        initial: ItemState,
        change: impl Fn(&Folder, &str) + Sync,
    ) -> (tempfile::TempDir, Folder, String, Restored) {
        let (dir, folder) = folder_with(
            folder_id,
            serde_json::json!({
                "query": { "state": ["active"] },
                "removal_threshold": { "files": 0, "fraction": 0.0, "ceiling": 0 }
            }),
            None,
        );
        std::fs::write(dir.path().join("note.md"), "the person's words\n").unwrap();
        assert_eq!(folder.scan().unwrap().created, 1);
        let id = landed(&folder, "note.md");
        folder
            .core
            .conn()
            .unwrap()
            .execute("DELETE FROM queue", [])
            .unwrap();
        folder.pull().unwrap();
        if initial == ItemState::Trashed {
            trashed_elsewhere(&folder, &id);
        } else {
            super::super::test_support::set_item_state(&folder, &id, "archived");
        }
        assert_eq!(folder.pull().unwrap().paused, 1);

        let point = &format!("folder-restore-decided:{id}");
        crate::fault::arm(point);
        let restored = std::thread::scope(|scope| {
            let following = scope.spawn(|| {
                let waited = std::time::Instant::now();
                while crate::fault::waiting(point) == 0 {
                    if waited.elapsed() > std::time::Duration::from_secs(10) {
                        crate::fault::release(point);
                        panic!("the restore never decided");
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                change(&folder, &id);
                crate::fault::release(point);
            });
            let restored = folder.restore();
            following.join().unwrap();
            restored
        })
        .unwrap();
        (dir, folder, id, restored)
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_restore_of_a_paused_removal_brings_back_no_item_trashed_elsewhere_while_it_decides() {
        let (_, _registry) = registry::tests::own_registry();
        let (_dir, folder, id, restored) = restore_while_changed(
            "01a00000-0000-7000-8000-00000000e7b1",
            ItemState::Archived,
            |_, _| {},
        );
        assert_eq!(restored.restored, 1, "{restored:?}");
        assert_eq!(
            transitions_queued(&folder, &id),
            [serde_json::json!({ "state": "active", "from": "archived" })]
        );

        let (_dir, folder, id, restored) = restore_while_changed(
            "01a00000-0000-7000-8000-00000000e7b2",
            ItemState::Archived,
            trashed_elsewhere,
        );
        assert_eq!(
            transitions_queued(&folder, &id),
            Vec::<serde_json::Value>::new(),
            "a move out of the bin was queued over a trash the restore never saw: {restored:?}"
        );
        assert_eq!(restored.restored, 0, "{restored:?}");
        assert_eq!(state_held(&folder, &id), ItemState::Trashed);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_paused_restore_brings_back_a_trashed_attachment_from_the_bin() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_with(
            "01a00000-0000-7000-8000-00000000e7c5",
            serde_json::json!({
                "query": { "types": ["core.note"], "state": ["active"] },
                "removal_threshold": { "files": 0, "fraction": 0.0, "ceiling": 0 }
            }),
            Some(serde_json::json!([])),
        );
        std::fs::write(dir.path().join("photo.png"), [7, 7, 5]).unwrap();
        std::fs::write(dir.path().join("note.md"), "![](photo.png)\n").unwrap();
        assert_eq!(folder.scan().unwrap().created, 2);
        let file = landed(&folder, "photo.png");
        let note = landed(&folder, "note.md");
        folder
            .core
            .conn()
            .unwrap()
            .execute("DELETE FROM queue", [])
            .unwrap();
        folder.pull().unwrap();
        super::super::test_support::set_item_state(&folder, &note, "archived");
        trashed_elsewhere(&folder, &file);
        let pulled = folder.pull().unwrap();
        let paused = state::paused(&folder.core.conn().unwrap(), state::Removal::Pull).unwrap();
        assert!(paused.iter().any(|path| path == "photo.png"), "{pulled:?}");
        folder.restore().unwrap();
        assert_eq!(
            transitions_queued(&folder, &file),
            [serde_json::json!({ "state": "active", "from": "trashed" })]
        );
        assert_eq!(state_held(&folder, &file), ItemState::Active);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_paused_restore_from_the_bin_respects_an_intervening_archive() {
        let (_, _registry) = registry::tests::own_registry();
        let (_dir, folder, id, restored) = restore_while_changed(
            "01a00000-0000-7000-8000-00000000e7c2",
            ItemState::Trashed,
            |folder, id| {
                folder
                    .core
                    .conn()
                    .unwrap()
                    .execute(
                        "UPDATE items SET state = 'archived', trashed_at = NULL WHERE id = ?1",
                        [id],
                    )
                    .unwrap();
            },
        );
        assert_eq!(restored.restored, 0);
        assert_eq!(state_held(&folder, &id), ItemState::Archived);
        assert!(folder.core.queue().unwrap().is_empty());

        let (_dir, folder, id, restored) = restore_while_changed(
            "01a00000-0000-7000-8000-00000000e7c4",
            ItemState::Trashed,
            |_, _| {},
        );
        assert_eq!(restored.restored, 1);
        assert_eq!(
            transitions_queued(&folder, &id),
            [serde_json::json!({ "state": "active", "from": "trashed" })]
        );
    }

    #[test]
    fn a_paused_directory_refuses_each_command_that_writes_and_changes_nothing() {
        let (_, _registry) = registry::tests::own_registry();
        let paused = paused_over(
            "01a00000-0000-7000-8000-00000000c611",
            &["one.md", "two.md"],
        );
        let folder = &paused.folder;
        let refused = |error: Result<()>| {
            assert!(
                matches!(&error, Err(crate::error::CoreError::SyncPaused)),
                "{error:?}"
            );
        };

        // The witness: each command acts on this state before the pause.
        let witness = kept(folder);
        assert!(witness.contains("one.md"), "{witness}");
        assert_eq!(
            state::paused(&folder.core.conn().unwrap(), state::Removal::Disk)
                .unwrap()
                .len(),
            2
        );

        folder.pause_sync().unwrap();
        refused(folder.confirm(ConfirmKind::Every, None).map(drop));
        refused(folder.restore().map(drop));
        refused(folder.remove_unmatched(&["one.md".into()]).map(drop));
        refused(folder.scan().map(drop));
        refused(folder.hydrate().map(drop));
        refused(folder.confirm_first_sync().map(drop));
        refused(folder.plan_first_sync().map(drop));
        assert_eq!(
            kept(folder),
            witness,
            "a refused command changed the folder"
        );

        folder.resume_sync().unwrap();
        folder.restore().unwrap();
        assert_ne!(kept(folder), witness);
    }

    #[test]
    fn a_paused_directory_leaves_a_first_sync_waiting() {
        let (_, _registry) = registry::tests::own_registry();
        let paused = paused_over("01a00000-0000-7000-8000-00000000c612", &["one.md"]);
        let folder = &paused.folder;
        folder.wait_for_confirmation().unwrap();
        folder.pause_sync().unwrap();
        assert!(matches!(
            folder.confirm_first_sync(),
            Err(crate::error::CoreError::SyncPaused)
        ));
        assert!(folder.awaiting_confirmation().unwrap());
        folder.resume_sync().unwrap();
        assert!(folder.confirm_first_sync().unwrap());
    }

    fn flag(path: &str, flag: &'static str, item: Option<&str>) -> Flagged {
        Flagged {
            path: path.into(),
            flag,
            reason: format!("{flag} at {path}"),
            item: item.map(str::to_string),
            over_limit: false,
        }
    }

    #[test]
    fn reports_the_items_own_flag_ahead_of_a_strangers_at_its_path() {
        let stranger = flag("notes/a.md", "conflict", Some("someone-else"));
        let own = flag("notes/moved.md", "unfetched", Some("item"));
        assert_eq!(
            flagged_for(&[stranger.clone(), own.clone()], "item", "notes/a.md"),
            Some(own)
        );
        let untied = flag("notes/a.md", "unreadable", None);
        assert_eq!(
            flagged_for(&[stranger.clone(), untied.clone()], "item", "notes/a.md"),
            Some(untied)
        );
        assert_eq!(flagged_for(&[stranger], "item", "notes/a.md"), None);
    }
}
