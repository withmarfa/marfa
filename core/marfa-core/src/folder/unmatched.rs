use std::collections::HashSet;
use std::path::Path;

use serde::Serialize;

use super::{
    Folder, copy_changed, lists::Lists, plainly_inside, pull::TakenAway, pull::misread, state,
};
use crate::Result;

/// A file the folder keeps whose item the folder's query does not match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Unmatched {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    /// Why removing the file would keep it, where it would, as a clause that follows `is kept:`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kept: Option<String>,
    /// Why the folder holds the file where it has no item yet: a new file the query would not hold, in a folder whose `outside_query` is `hold`. Removing unmatched files never takes it away.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub held: Option<String>,
}

/// What removing unmatched files did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct UnmatchedRemoved {
    /// The files taken away. Their items are unchanged.
    pub removed: Vec<Unmatched>,
    /// The files left in place, each with why.
    pub kept: Vec<Unmatched>,
    /// The folder's placements of the removed files' items, ended and queued to be sent.
    pub ended: usize,
}

impl Folder {
    /// The unmatched files of the folder at `root` as the last pull left them, read from its store without claiming it, so it answers beside a running watch.
    pub fn unmatched_of(root: impl AsRef<Path>) -> Result<Vec<Unmatched>> {
        Folder::reading(root.as_ref())?.unmatched_files()
    }

    /// The files whose items the last pull left in place because the query no longer matches them, in path order. Each says why removing it would keep it, where it would.
    pub fn unmatched_files(&self) -> Result<Vec<Unmatched>> {
        self.refuse_if_gone()?;
        let (unmatched, bound) = {
            let conn = self.core.conn()?;
            (state::unmatched(&conn)?, state::every_bound(&conn)?)
        };
        let held = state::held_outside(&*self.core.conn()?)?;
        let unmatched: HashSet<String> = unmatched.into_iter().collect();
        let mut rows: Vec<state::Bound> = bound
            .into_iter()
            .filter(|row| unmatched.contains(&row.item_id))
            .collect();
        if rows.is_empty() {
            return Ok(held.into_iter().map(held_entry).collect());
        }
        rows.sort_by(|a, b| a.path.cmp(&b.path));
        let settings = self.settings()?;
        let lists = settings.lists()?;
        let members = self.members(&settings)?;
        let recorded = state::new_outside_state(&*self.core.conn()?)?;
        let mut files = rows
            .into_iter()
            .map(|row| {
                let row = as_removable(row, &recorded);
                let kept = self.kept_because(&row, &members, &settings, &lists)?;
                Ok(entry(&row, kept))
            })
            .collect::<Result<Vec<Unmatched>>>()?;
        files.extend(held.into_iter().map(held_entry));
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }

    /// Takes away the named unmatched files, each only while it is still unmatched, still the bytes the folder wrote, and has no edit waiting to be sent. A file that cannot go is kept and reported, and the rest go on. A path named twice is taken once, and one that is not plainly inside the folder, or names no unmatched file, is kept.
    pub fn remove_unmatched(&self, paths: &[String]) -> Result<UnmatchedRemoved> {
        self.refuse_if_gone()?;
        self.refuse_while_stopped()?;
        self.refuse_while_waiting()?;
        let mut done = UnmatchedRemoved::default();
        if paths.is_empty() {
            return Ok(done);
        }
        let settings = self.settings()?;
        let lists = settings.lists()?;
        let members = self.members(&settings)?;
        let mut context = crate::reach::Context::capture(&*self.core.conn()?)?;
        let mut unmatched: Vec<String> = state::unmatched(&*self.core.conn()?)?;
        let recorded = state::new_outside_state(&*self.core.conn()?)?;
        let held = state::held_outside(&*self.core.conn()?)?;
        let mut named = HashSet::new();
        for path in paths {
            if !named.insert(path.as_str()) {
                continue;
            }
            let unbound = |why: &str| Unmatched {
                path: path.clone(),
                item_id: None,
                kept: Some(why.into()),
                held: None,
            };
            if !plainly_inside(&self.root_dir, path) {
                let reason = "it is not inside the folder";
                match state::bound_at(&*self.core.conn()?, path)? {
                    Some(row) => done.kept.push(entry(&row, Some(reason.into()))),
                    None => done.kept.push(unbound(reason)),
                }
                continue;
            }
            if held.contains(path) {
                done.kept.push(unbound(
                    "it is held outside the query with no item, which removing unmatched files never takes away",
                ));
                continue;
            }
            let Some(row) = state::bound_at(&*self.core.conn()?, path)? else {
                done.kept.push(unbound("it is not a file of the folder"));
                continue;
            };
            let row = as_removable(row, &recorded);
            let kept = if unmatched.contains(&row.item_id) {
                self.kept_because(&row, &members, &settings, &lists)?
            } else {
                Some("it is not unmatched any more".into())
            };
            if kept.is_some() {
                done.kept.push(entry(&row, kept));
                continue;
            }
            match self.take_away(&row, &mut context) {
                Ok(TakenAway::Ended(ended)) => {
                    done.ended += ended;
                    done.removed.push(entry(&row, None));
                    if state::bound_to_item(&*self.core.conn()?, &row.item_id)?.is_none() {
                        unmatched.retain(|id| *id != row.item_id);
                        let conn = self.core.conn()?;
                        let mut outside = state::new_outside_state(&conn)?;
                        if outside.contains(&row.item_id) {
                            outside.retain(|id| *id != row.item_id);
                            state::set_new_outside_state(&conn, &outside)?;
                        }
                    }
                }
                Ok(TakenAway::Kept) => done.kept.push(entry(
                    &row,
                    Some("it changed while it was being removed".into()),
                )),
                Ok(
                    TakenAway::Held(reason) | TakenAway::Refused(reason) | TakenAway::Busy(reason),
                ) => done.kept.push(entry(&row, Some(reason))),
                Err(error) if copy_changed(&error) => return Err(error),
                Err(error) => done.kept.push(entry(&row, Some(error.to_string()))),
            }
        }
        state::set_unmatched(&*self.core.conn()?, &unmatched)?;
        self.settle_retained()?;
        Ok(done)
    }

    fn kept_because(
        &self,
        row: &state::Bound,
        members: &HashSet<String>,
        settings: &super::Settings,
        lists: &Lists,
    ) -> Result<Option<String>> {
        if let Some(why) = self.not_writing_at(lists, &row.path) {
            return Ok(Some(format!("it is not the folder's to remove: {why}")));
        }
        if !plainly_inside(&self.root_dir, &row.path) {
            return Ok(Some("it is not inside the folder".into()));
        }
        let item =
            crate::store::items_by_ids(&*self.core.conn()?, std::slice::from_ref(&row.item_id))?
                .pop();
        match item {
            None => return Ok(Some("its item is not in this copy any more".into())),
            Some(_) if members.contains(&row.item_id) => {
                return Ok(Some("its item matches the query again".into()));
            }
            Some(item)
                if !settings.holds_state(item.state)
                    && !state::new_outside_state(&*self.core.conn()?)?.contains(&item.id) =>
            {
                return Ok(Some(
                    "its item left the query's states, which the next pull settles".into(),
                ));
            }
            Some(_) => {}
        }
        // As stored: `as_removable` takes the file's bytes for the folder's own.
        let stored = state::bound_at(&*self.core.conn()?, &row.path)?;
        if let Some(why) = self.untaken_edit(stored.as_ref().unwrap_or(row))? {
            return Ok(Some(why.into()));
        }
        if !row.writes.queued.is_empty()
            || crate::store::item_waits(&*self.core.conn()?, &row.item_id)?
        {
            return Ok(Some("an edit of it waits to be sent".into()));
        }
        Ok(match self.read(self.root.join(&row.path)) {
            Ok(found) if misread(row, &found) => Some("it holds text its item does not".into()),
            Ok(found) if row.written_hash.as_deref() == Some(state::hash(&found).as_str()) => None,
            Ok(_) => Some("its bytes differ from what the folder wrote".into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Some("it is not in the directory, which the next scan settles".into())
            }
            Err(error) => Some(format!("it cannot be read: {error}")),
        })
    }
}

/// A file made from a new file outside the query's states holds bytes the folder never wrote; the scan's read of them stands for what it wrote, so they go while unchanged.
fn as_removable(mut row: state::Bound, recorded: &[String]) -> state::Bound {
    if row.written_hash.is_none() && recorded.contains(&row.item_id) {
        row.written_hash = Some(row.content_hash.clone());
    }
    row
}

fn entry(row: &state::Bound, kept: Option<String>) -> Unmatched {
    Unmatched {
        path: row.path.clone(),
        item_id: Some(row.item_id.clone()),
        kept,
        held: None,
    }
}

pub(super) const HELD_OUTSIDE_REASON: &str = "is a new file that the folder's query would not hold, so it is held on disk and not sent, with no item: it is sent once its content matches the query, or once the folder's `outside_query` is `send`";

fn held_entry(path: String) -> Unmatched {
    Unmatched {
        path,
        item_id: None,
        kept: None,
        held: Some(HELD_OUTSIDE_REASON.into()),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    #[cfg(debug_assertions)]
    use super::super::test_support::{deletes_queued, past_the_grace};
    use super::super::test_support::{
        folder_with, landed, scanned_folder_with, set_item_state, write_note,
    };
    use super::super::{Folder, registry, state};

    fn removable() -> (
        impl std::ops::Deref<Target = tempfile::TempDir>,
        Folder,
        String,
    ) {
        removable_at("new.md")
    }

    fn removable_at(
        path: &str,
    ) -> (
        impl std::ops::Deref<Target = tempfile::TempDir>,
        Folder,
        String,
    ) {
        removable_with(path, "")
    }

    fn removable_with(
        path: &str,
        line: &str,
    ) -> (
        impl std::ops::Deref<Target = tempfile::TempDir>,
        Folder,
        String,
    ) {
        let (dir, folder) = scanned_folder_with(
            serde_json::json!({ "query": { "state": ["active"] } }),
            None,
        );
        let file = dir.path().join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let text = format!("---\ntitle: new\nstate: archived\n{line}---\nbody\n");
        std::fs::write(&file, text).unwrap();
        #[cfg(target_os = "macos")]
        super::super::test_support::created_years_ago(&file);
        assert_eq!(folder.scan().unwrap().created, 1);
        folder.scan().unwrap();
        let id = landed(&folder, path);
        let conn = folder.core.conn().unwrap();
        conn.execute("DELETE FROM queue", []).unwrap();
        drop(conn);
        set_item_state(&folder, &id, "archived");
        assert_eq!(folder.pull().unwrap().unmatched, 1);
        let conn = folder.core.conn().unwrap();
        let mut row = state::bound_at(&conn, path).unwrap().unwrap();
        row.writes.queued.clear();
        state::bind(&conn, &row).unwrap();
        drop(conn);
        (dir, folder, id)
    }

    fn sub_made_a_link(dir: &Path, elsewhere: &Path) {
        std::fs::rename(dir.join("sub"), elsewhere.join("sub")).unwrap();
        std::os::unix::fs::symlink(elsewhere.join("sub"), dir.join("sub")).unwrap();
    }

    fn kept_reasons(done: &super::UnmatchedRemoved) -> Vec<(&str, &str)> {
        done.kept
            .iter()
            .map(|file| (file.path.as_str(), file.kept.as_deref().unwrap_or("")))
            .collect()
    }

    #[test]
    fn removing_unmatched_keeps_each_path_it_may_not_take_once_and_touches_nothing_outside() {
        let (dir, folder, id) = removable();
        let bytes = std::fs::read(dir.path().join("new.md")).unwrap();
        let outside = tempfile::tempdir_in(dir.path().parent().unwrap()).unwrap();
        std::fs::write(outside.path().join("new.md"), &bytes).unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("link")).unwrap();
        let sibling = outside.path().file_name().unwrap().to_str().unwrap();
        let escape = format!("../{sibling}/new.md");
        let absolute = outside.path().join("new.md").display().to_string();
        let paths: Vec<String> = [
            "new.md",
            "new.md",
            &escape,
            &absolute,
            "link/new.md",
            "",
            "./new.md",
            "missing.md",
        ]
        .map(str::to_string)
        .to_vec();

        let done = folder.remove_unmatched(&paths).unwrap();

        let removed: Vec<&str> = done.removed.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(removed, ["new.md"], "{done:?}");
        let outside_reason = "it is not inside the folder";
        assert_eq!(
            kept_reasons(&done),
            [
                (escape.as_str(), outside_reason),
                (absolute.as_str(), outside_reason),
                ("link/new.md", outside_reason),
                ("", outside_reason),
                ("./new.md", outside_reason),
                ("missing.md", "it is not a file of the folder"),
            ],
            "{done:?}"
        );
        assert!(!dir.path().join("new.md").exists());
        assert_eq!(std::fs::read(outside.path().join("new.md")).unwrap(), bytes);
        assert!(dir.path().join("link").is_symlink());
        assert!(folder.core.get(&id).unwrap().is_some(), "the item went");
    }

    #[test]
    fn removing_unmatched_keeps_a_file_replaced_by_a_link_and_leaves_what_it_names() {
        let (dir, folder, _) = removable();
        let bytes = std::fs::read(dir.path().join("new.md")).unwrap();
        let outside = tempfile::tempdir_in(dir.path().parent().unwrap()).unwrap();
        let target = outside.path().join("new.md");
        std::fs::write(&target, &bytes).unwrap();
        std::fs::remove_file(dir.path().join("new.md")).unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join("new.md")).unwrap();

        let done = folder.remove_unmatched(&["new.md".into()]).unwrap();

        assert!(done.removed.is_empty(), "{done:?}");
        assert_eq!(done.kept.len(), 1, "{done:?}");
        assert!(done.kept[0].kept.is_some(), "{done:?}");
        assert!(dir.path().join("new.md").is_symlink());
        assert_eq!(std::fs::read(&target).unwrap(), bytes);
    }

    #[test]
    fn removing_unmatched_keeps_a_file_held_outside_the_query_and_says_so() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_with(
            "01a00000-0000-7000-8000-00000000b0f1",
            serde_json::json!({ "query": { "state": ["active"] }, "outside_query": "hold" }),
            None,
        );
        write_note(dir.path(), "in.md", "");
        write_note(dir.path(), "out.md", "state: archived\n");
        assert_eq!(folder.scan().unwrap().held_outside, 1);
        landed(&folder, "in.md");

        let done = folder
            .remove_unmatched(&["out.md".into(), "out.md".into()])
            .unwrap();

        assert!(done.removed.is_empty(), "{done:?}");
        assert_eq!(done.kept.len(), 1, "{done:?}");
        assert_eq!(done.kept[0].path, "out.md");
        assert!(
            done.kept[0]
                .kept
                .as_deref()
                .is_some_and(|reason| reason.contains("held")),
            "{done:?}"
        );
        assert!(Path::new(&dir.path().join("out.md")).is_file());
    }

    #[test]
    fn removing_unmatched_keeps_a_file_with_an_edge_line_that_names_no_item() {
        let (dir, folder, _) = removable_with("new.md", "child-of: \"[[Nobody]]\"\n");

        let done = folder.remove_unmatched(&["new.md".into()]).unwrap();

        assert!(done.removed.is_empty(), "{done:?}");
        assert!(
            kept_reasons(&done)[0].1.contains("held or refused"),
            "{done:?}"
        );
        assert!(dir.path().join("new.md").is_file());
    }

    #[test]
    fn removing_unmatched_names_the_item_of_a_bound_file_behind_a_link() {
        let (dir, folder, id) = removable_at("sub/new.md");
        let elsewhere = tempfile::tempdir_in(dir.path().parent().unwrap()).unwrap();
        sub_made_a_link(dir.path(), elsewhere.path());

        let done = folder.remove_unmatched(&["sub/new.md".into()]).unwrap();

        assert!(done.removed.is_empty(), "{done:?}");
        assert_eq!(done.kept.len(), 1, "{done:?}");
        assert_eq!(
            done.kept[0].item_id.as_deref(),
            Some(id.as_str()),
            "{done:?}"
        );
        assert!(elsewhere.path().join("sub/new.md").is_file());
    }

    #[cfg(debug_assertions)]
    #[test]
    fn removing_unmatched_keeps_a_file_whose_directory_becomes_a_link_as_it_goes() {
        const POINT: &str = "folder-take-away-ended";
        let (dir, folder, id) = removable_at("sub/new.md");
        let bytes = std::fs::read(dir.path().join("sub/new.md")).unwrap();
        let elsewhere = tempfile::tempdir_in(dir.path().parent().unwrap()).unwrap();
        crate::fault::arm(POINT);
        let swapper = {
            let (root, elsewhere) = (dir.path().to_path_buf(), elsewhere.path().to_path_buf());
            std::thread::spawn(move || {
                while crate::fault::waiting(POINT) == 0 {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                sub_made_a_link(&root, &elsewhere);
                crate::fault::release(POINT);
            })
        };

        let done = folder.remove_unmatched(&["sub/new.md".into()]).unwrap();
        swapper.join().unwrap();

        assert!(done.removed.is_empty(), "{done:?}");
        assert_eq!(done.kept.len(), 1, "{done:?}");
        assert_eq!(
            done.kept[0].item_id.as_deref(),
            Some(id.as_str()),
            "{done:?}"
        );
        assert!(
            done.kept[0]
                .kept
                .as_deref()
                .is_some_and(|reason| reason.contains("symbolic link")),
            "{done:?}"
        );
        let conn = folder.core.conn().unwrap();
        assert!(state::bound_at(&conn, "sub/new.md").unwrap().is_some());
        assert_eq!(
            std::fs::read(elsewhere.path().join("sub/new.md")).unwrap(),
            bytes
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    fn removing_unmatched_stopped_at_any_step_never_reads_the_gap_as_a_delete() {
        for point in [
            "crash-before-take-away",
            "crash-after-withdraw",
            "crash-after-take-away",
        ] {
            let (dir, folder, id) = removable();
            let root = dir.path().to_path_buf();
            {
                let _stop = crate::fault::fail_on_this_thread(point);
                let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    folder.remove_unmatched(&["new.md".into()])
                }));
                assert!(stopped.is_err(), "{point}: it did not stop");
            }
            drop(folder);
            let folder = Folder::open(&root, None).unwrap();
            folder.scan().unwrap();
            let journaled = state::journaled(&folder.core.conn().unwrap())
                .unwrap()
                .iter()
                .any(|row| row.path == "new.md");
            if journaled {
                past_the_grace(&folder, "new.md");
                folder.scan().unwrap();
            }

            assert!(deletes_queued(&folder).is_empty(), "{point}");
            let item = folder.core.get(&id).unwrap().unwrap();
            assert_eq!(item.state, crate::model::ItemState::Archived, "{point}");
            let bound = state::bound_at(&folder.core.conn().unwrap(), "new.md").unwrap();
            assert_eq!(
                bound.is_some(),
                root.join("new.md").exists(),
                "{point}: the binding and the file disagree"
            );
            if point != "crash-before-take-away" {
                assert!(!root.join("new.md").exists(), "{point}");
            }
            let held = point == "crash-before-take-away" && !births_kept(&root, "new.md");
            assert_eq!(
                state::taken(&folder.core.conn().unwrap()).unwrap().len(),
                usize::from(held),
                "{point}"
            );
            if held {
                assert!(held_in_status(&folder, "new.md"));
            }
        }
    }

    #[cfg(debug_assertions)]
    fn stopped_at(folder: Folder, root: &Path, path: &str, point: &str) -> Folder {
        {
            let _stop = crate::fault::fail_on_this_thread(point);
            let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                folder.remove_unmatched(&[path.into()])
            }));
            assert!(stopped.is_err(), "{point}: it did not stop");
        }
        drop(folder);
        Folder::open(root, None).unwrap()
    }

    #[cfg(debug_assertions)]
    fn scanned_past_the_grace(folder: &Folder, path: &str) {
        folder.scan().unwrap();
        let journaled = state::journaled(&folder.core.conn().unwrap())
            .unwrap()
            .iter()
            .any(|row| row.path == path);
        if journaled {
            past_the_grace(folder, path);
            folder.scan().unwrap();
        }
    }

    #[cfg(debug_assertions)]
    fn births_kept(root: &Path, path: &str) -> bool {
        std::fs::metadata(root.join(path))
            .unwrap()
            .created()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .is_some_and(|age| !age.is_zero())
    }

    #[cfg(debug_assertions)]
    fn held_until_removed(folder: &Folder, root: &Path, path: &str) {
        assert_eq!(state::taken(&folder.core.conn().unwrap()).unwrap().len(), 1);
        let conn = folder.core.conn().unwrap();
        let bound = state::bound_at(&conn, path).unwrap().unwrap();
        let records = state::taken(&conn).unwrap();
        assert!(records.iter().any(|(name, record)| {
            name == path
                && record
                    .as_ref()
                    .is_some_and(|taken| taken.item_id == bound.item_id)
        }));
        drop(conn);
        assert!(held_in_status(folder, path));
        assert!(folder.core.queue().unwrap().iter().all(|write| !matches!(
            write.kind,
            crate::model::WriteKind::UpdateItem | crate::model::WriteKind::DeleteItem
        )));
        std::fs::remove_file(root.join(path)).unwrap();
        scanned_past_the_grace(folder, path);
        assert!(folder.core.queue().unwrap().iter().all(|write| !matches!(
            write.kind,
            crate::model::WriteKind::UpdateItem | crate::model::WriteKind::DeleteItem
        )));
        let conn = folder.core.conn().unwrap();
        assert!(state::bound_at(&conn, path).unwrap().is_none());
        assert!(state::taken(&conn).unwrap().is_empty());
    }

    #[cfg(debug_assertions)]
    fn held_in_status(folder: &Folder, path: &str) -> bool {
        folder.status().unwrap().files.iter().any(|file| {
            file.path == path
                && file.status == "held"
                && file.flag == Some(super::super::pull::REMOVING)
                && file.reason.is_some()
        })
    }

    #[cfg(debug_assertions)]
    #[test]
    fn removing_unmatched_refused_after_the_move_aside_never_reads_the_gap_as_a_delete() {
        let (dir, folder, id) = removable();
        let done = {
            let _refused = crate::fault::fail_on_this_thread("withdraw-look-refused");
            folder.remove_unmatched(&["new.md".into()]).unwrap()
        };
        assert!(done.removed.is_empty(), "{done:?}");
        assert!(!dir.path().join("new.md").exists());

        scanned_past_the_grace(&folder, "new.md");

        assert!(deletes_queued(&folder).is_empty());
        let item = folder.core.get(&id).unwrap().unwrap();
        assert_eq!(item.state, crate::model::ItemState::Archived);
        let conn = folder.core.conn().unwrap();
        assert!(state::bound_at(&conn, "new.md").unwrap().is_none());
        assert!(state::taken(&conn).unwrap().is_empty());
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_later_delete_of_a_file_that_stayed_requires_a_confirmed_identity() {
        let (dir, folder, _) = removable();
        let root = dir.path().to_path_buf();
        let folder = stopped_at(folder, &root, "new.md", "crash-before-take-away");

        folder.scan().unwrap();
        if !births_kept(&root, "new.md") {
            return held_until_removed(&folder, &root, "new.md");
        }
        assert!(
            state::taken(&folder.core.conn().unwrap())
                .unwrap()
                .is_empty()
        );
        assert!(
            state::bound_at(&folder.core.conn().unwrap(), "new.md")
                .unwrap()
                .is_some()
        );
        std::fs::remove_file(root.join("new.md")).unwrap();
        scanned_past_the_grace(&folder, "new.md");

        assert_eq!(deletes_queued(&folder).len(), 1);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_later_delete_of_a_restored_file_requires_a_confirmed_identity() {
        let (dir, folder, _) = removable();
        let root = dir.path().to_path_buf();
        let folder = stopped_at(folder, &root, "new.md", "crash-after-withdraw");
        fn reserved_below(dir: &Path, found: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if entry.file_type().unwrap().is_dir() {
                    reserved_below(&path, found);
                } else if super::super::landing::is_reserved(&path) {
                    found.push(path);
                }
            }
        }
        let mut aside = Vec::new();
        reserved_below(&root, &mut aside);
        assert_eq!(aside.len(), 1, "{aside:?}");
        std::fs::rename(&aside[0], root.join("new.md")).unwrap();

        folder.scan().unwrap();
        if !births_kept(&root, "new.md") {
            return held_until_removed(&folder, &root, "new.md");
        }
        {
            let conn = folder.core.conn().unwrap();
            assert!(state::taken(&conn).unwrap().is_empty());
            assert!(state::bound_at(&conn, "new.md").unwrap().is_some());
        }
        std::fs::remove_file(root.join("new.md")).unwrap();
        scanned_past_the_grace(&folder, "new.md");

        assert_eq!(deletes_queued(&folder).len(), 1);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_removal_stopped_before_the_move_aside_then_deleted_by_the_owner_keeps_the_item() {
        let (dir, folder, id) = removable();
        let root = dir.path().to_path_buf();
        let folder = stopped_at(folder, &root, "new.md", "crash-before-take-away");
        std::fs::remove_file(root.join("new.md")).unwrap();

        scanned_past_the_grace(&folder, "new.md");

        assert!(deletes_queued(&folder).is_empty());
        assert!(folder.core.get(&id).unwrap().is_some());
        let conn = folder.core.conn().unwrap();
        assert!(state::bound_at(&conn, "new.md").unwrap().is_none());
        assert!(state::taken(&conn).unwrap().is_empty());
    }

    #[cfg(debug_assertions)]
    #[test]
    fn matching_bytes_without_a_recorded_birth_stay_held_until_the_path_is_empty() {
        for born in [None, Some(0)] {
            let (dir, folder, _) = removable();
            let root = dir.path();
            let folder = stopped_at(folder, root, "new.md", "crash-before-take-away");
            let conn = folder.core.conn().unwrap();
            let mut records = state::taken(&conn).unwrap();
            let (path, record) = records.pop().unwrap();
            let mut record = record.unwrap();
            record.born = born;
            state::set_taken(&conn, &path, &record).unwrap();
            drop(conn);
            folder.scan().unwrap();
            held_until_removed(&folder, root, &path);
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_removal_stopped_before_the_move_aside_holds_another_file_at_its_path() {
        let (dir, folder, _) = removable();
        let root = dir.path().to_path_buf();
        let folder = stopped_at(folder, &root, "new.md", "crash-before-take-away");
        let mut bytes = std::fs::read(root.join("new.md")).unwrap();
        bytes.extend_from_slice(b"\nsaved by another program\n");
        std::fs::write(root.join("new.md.saved"), &bytes).unwrap();
        std::fs::rename(root.join("new.md.saved"), root.join("new.md")).unwrap();
        let queued = folder.core.queue().unwrap().len();

        folder.scan().unwrap();

        assert_eq!(
            folder.core.queue().unwrap().len(),
            queued,
            "it sent the file"
        );
        let conn = folder.core.conn().unwrap();
        assert!(state::bound_at(&conn, "new.md").unwrap().is_some());
        assert_eq!(state::taken(&conn).unwrap().len(), 1);
        drop(conn);
        assert!(held_in_status(&folder, "new.md"));
        std::fs::remove_file(root.join("new.md")).unwrap();
        scanned_past_the_grace(&folder, "new.md");
        assert!(deletes_queued(&folder).is_empty());
        assert!(
            state::taken(&folder.core.conn().unwrap())
                .unwrap()
                .is_empty()
        );
    }

    #[cfg(debug_assertions)]
    fn edited_in_place(root: &Path, path: &str) {
        use std::io::Write as _;
        std::fs::OpenOptions::new()
            .append(true)
            .open(root.join(path))
            .unwrap()
            .write_all(b"edited in place\n")
            .unwrap();
    }

    // The witness that another file stays held is `a_removal_stopped_before_the_move_aside_holds_another_file_at_its_path`.
    #[cfg(debug_assertions)]
    #[test]
    fn a_removal_stopped_before_the_move_aside_sends_an_edit_in_place() {
        let (dir, folder, id) = removable();
        let root = dir.path().to_path_buf();
        let folder = stopped_at(folder, &root, "new.md", "crash-before-take-away");
        edited_in_place(&root, "new.md");

        folder.scan().unwrap();

        if !births_kept(&root, "new.md") {
            return held_until_removed(&folder, &root, "new.md");
        }
        {
            let conn = folder.core.conn().unwrap();
            assert!(state::taken(&conn).unwrap().is_empty());
            let bound = state::bound_at(&conn, "new.md").unwrap();
            assert_eq!(bound.map(|bound| bound.item_id), Some(id));
        }
        assert!(
            sent_saying(&folder, "edited in place"),
            "{:?}",
            updates_and_deletes(&folder)
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    fn an_edit_in_place_after_a_stopped_removal_with_no_recorded_birth_is_held_as_untold() {
        let (dir, folder, _) = removable();
        let root = dir.path();
        let folder = stopped_at(folder, root, "new.md", "crash-before-take-away");
        let conn = folder.core.conn().unwrap();
        let (path, record) = state::taken(&conn).unwrap().pop().unwrap();
        let mut record = record.unwrap();
        record.born = None;
        state::set_taken(&conn, &path, &record).unwrap();
        drop(conn);
        edited_in_place(root, &path);

        folder.scan().unwrap();

        assert!(held_saying(
            &folder,
            &path,
            "Marfa cannot tell whether the file at its path is the one it was removing"
        ));
        assert!(!held_saying(&folder, &path, "another file"));
        held_until_removed(&folder, root, &path);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_removal_stopped_before_the_move_aside_holds_a_file_behind_a_link_until_it_is_back() {
        let (dir, folder, _) = removable_at("sub/new.md");
        let root = dir.path().to_path_buf();
        let folder = stopped_at(folder, &root, "sub/new.md", "crash-before-take-away");
        let elsewhere = tempfile::tempdir_in(root.parent().unwrap()).unwrap();
        sub_made_a_link(&root, elsewhere.path());

        scanned_past_the_grace(&folder, "sub/new.md");

        assert!(deletes_queued(&folder).is_empty());
        let conn = folder.core.conn().unwrap();
        assert!(state::bound_at(&conn, "sub/new.md").unwrap().is_some());
        assert_eq!(state::taken(&conn).unwrap().len(), 1);
        drop(conn);
        assert!(held_in_status(&folder, "sub/new.md"));
        assert!(elsewhere.path().join("sub/new.md").is_file());

        std::fs::remove_file(root.join("sub")).unwrap();
        std::fs::rename(elsewhere.path().join("sub"), root.join("sub")).unwrap();
        folder.scan().unwrap();
        if !births_kept(&root, "sub/new.md") {
            return held_until_removed(&folder, &root, "sub/new.md");
        }
        let conn = folder.core.conn().unwrap();
        assert!(state::taken(&conn).unwrap().is_empty());
        assert!(state::bound_at(&conn, "sub/new.md").unwrap().is_some());
    }

    #[cfg(debug_assertions)]
    fn updates_and_deletes(folder: &Folder) -> Vec<(crate::model::WriteKind, String)> {
        folder
            .core
            .queue()
            .unwrap()
            .into_iter()
            .filter(|write| {
                matches!(
                    write.kind,
                    crate::model::WriteKind::CreateItem
                        | crate::model::WriteKind::UpdateItem
                        | crate::model::WriteKind::DeleteItem
                )
            })
            .map(|write| (write.kind, write.body.to_string()))
            .collect()
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_stopped_removal_is_settled_before_the_scan_reads_what_is_at_its_path() {
        const POINT: &str = "folder-scan-read";
        let (dir, folder, _) = removable();
        let root = dir.path().to_path_buf();
        let elsewhere = tempfile::tempdir_in(root.parent().unwrap()).unwrap();
        let folder = stopped_at(folder, &root, "new.md", "crash-before-take-away");
        std::fs::rename(root.join("new.md"), elsewhere.path().join("new.md")).unwrap();
        std::fs::write(
            root.join("new.md"),
            "---\ntitle: new\nstate: archived\n---\nreplacement text\n",
        )
        .unwrap();
        crate::fault::arm(POINT);
        let restorer = {
            let (root, elsewhere) = (root.clone(), elsewhere.path().to_path_buf());
            std::thread::spawn(move || {
                while crate::fault::waiting(POINT) == 0 {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                std::fs::rename(elsewhere.join("new.md"), root.join("new.md")).unwrap();
                crate::fault::release(POINT);
            })
        };

        folder.scan().unwrap();
        restorer.join().unwrap();

        let sent = updates_and_deletes(&folder);
        assert!(
            !sent
                .iter()
                .any(|(_, body)| body.contains("replacement text")),
            "it sent the file it read: {sent:?}"
        );
        assert_eq!(state::taken(&folder.core.conn().unwrap()).unwrap().len(), 1);
        folder.scan().unwrap();
        if !births_kept(&root, "new.md") {
            return held_until_removed(&folder, &root, "new.md");
        }
        assert!(updates_and_deletes(&folder).is_empty());
        let conn = folder.core.conn().unwrap();
        assert!(state::taken(&conn).unwrap().is_empty());
        assert!(state::bound_at(&conn, "new.md").unwrap().is_some());
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_removal_stopped_before_the_move_aside_follows_its_directory_moved_inside_the_folder() {
        let (dir, folder, id) = removable_at("sub/new.md");
        let root = dir.path().to_path_buf();
        let folder = stopped_at(folder, &root, "sub/new.md", "crash-before-take-away");
        std::fs::rename(root.join("sub"), root.join("moved")).unwrap();
        std::fs::create_dir(root.join("sub")).unwrap();

        folder.scan().unwrap();
        folder.scan().unwrap();

        assert!(updates_and_deletes(&folder).is_empty());
        let conn = folder.core.conn().unwrap();
        assert!(state::taken(&conn).unwrap().is_empty());
        assert!(state::bound_at(&conn, "sub/new.md").unwrap().is_none());
        let bound = state::bound_at(&conn, "moved/new.md").unwrap();
        assert_eq!(bound.map(|bound| bound.item_id), Some(id));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_removal_stopped_before_the_move_aside_holds_its_binding_while_a_directory_is_unread() {
        let (dir, folder, id) = removable_at("sub/new.md");
        let root = dir.path().to_path_buf();
        let elsewhere = tempfile::tempdir_in(root.parent().unwrap()).unwrap();
        std::fs::create_dir(root.join("locked")).unwrap();
        let folder = stopped_at(folder, &root, "sub/new.md", "crash-before-take-away");
        std::fs::rename(root.join("sub"), elsewhere.path().join("sub")).unwrap();
        std::fs::create_dir(root.join("sub")).unwrap();
        {
            let _locked = crate::test_folders::locked(root.join("locked"), 0o000);
            scanned_past_the_grace(&folder, "sub/new.md");

            assert!(deletes_queued(&folder).is_empty());
            let conn = folder.core.conn().unwrap();
            assert_eq!(state::taken(&conn).unwrap().len(), 1);
            let bound = state::bound_at(&conn, "sub/new.md").unwrap();
            assert_eq!(bound.map(|bound| bound.item_id), Some(id.clone()));
            drop(conn);
            assert!(held_in_status(&folder, "sub/new.md"));
        }
        std::fs::remove_dir(root.join("sub")).unwrap();
        std::fs::rename(elsewhere.path().join("sub"), root.join("sub")).unwrap();
        folder.scan().unwrap();
        if !births_kept(&root, "sub/new.md") {
            return held_until_removed(&folder, &root, "sub/new.md");
        }

        assert!(updates_and_deletes(&folder).is_empty());
        let conn = folder.core.conn().unwrap();
        assert!(state::taken(&conn).unwrap().is_empty());
        let bound = state::bound_at(&conn, "sub/new.md").unwrap();
        assert_eq!(bound.map(|bound| bound.item_id), Some(id));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_reused_inode_with_the_recorded_birth_and_bytes_stays_held() {
        let (dir, folder, _) = removable();
        let root = dir.path().to_path_buf();
        let folder = stopped_at(folder, &root, "new.md", "crash-before-take-away");
        let bytes = std::fs::read(root.join("new.md")).unwrap();
        std::fs::write(root.join("new.md.saved"), &bytes).unwrap();
        std::fs::rename(root.join("new.md.saved"), root.join("new.md")).unwrap();
        let conn = folder.core.conn().unwrap();
        let (path, record) = state::taken(&conn).unwrap().pop().unwrap();
        let mut record = record.unwrap();
        record.at = super::super::landing::identity(
            &crate::directory::Metadata::at(&root.join(&path)).unwrap(),
        );
        state::set_taken(&conn, &path, &record).unwrap();
        drop(conn);

        folder.scan().unwrap();

        assert_eq!(state::taken(&folder.core.conn().unwrap()).unwrap().len(), 1);
        assert!(held_in_status(&folder, &path));
        assert!(updates_and_deletes(&folder).is_empty());
    }

    #[cfg(debug_assertions)]
    fn unreadable_taken(folder: &Folder) {
        let changed = folder
            .core
            .conn()
            .unwrap()
            .execute(
                "UPDATE meta SET value = 'unreadable' WHERE key LIKE 'folder_taken:%'",
                [],
            )
            .unwrap();
        assert_eq!(changed, 1);
    }

    #[cfg(debug_assertions)]
    fn held_saying(folder: &Folder, path: &str, said: &str) -> bool {
        held_in_status(folder, path)
            && folder.status().unwrap().files.iter().any(|file| {
                file.path == path && file.reason.as_deref().is_some_and(|why| why.contains(said))
            })
    }

    #[cfg(debug_assertions)]
    #[test]
    fn an_unreadable_removal_record_says_how_to_settle_it_while_a_file_is_at_its_path() {
        let (dir, folder, _) = removable();
        let root = dir.path().to_path_buf();
        let folder = stopped_at(folder, &root, "new.md", "crash-before-take-away");
        unreadable_taken(&folder);

        folder.scan().unwrap();

        assert!(held_saying(&folder, "new.md", "marfa folders scan"));
        assert!(updates_and_deletes(&folder).is_empty());
        held_until_removed_unread(&folder, &root, "new.md");
    }

    #[cfg(debug_assertions)]
    fn held_until_removed_unread(folder: &Folder, root: &Path, path: &str) {
        std::fs::remove_file(root.join(path)).unwrap();
        scanned_past_the_grace(folder, path);
        assert!(deletes_queued(folder).is_empty());
        let conn = folder.core.conn().unwrap();
        assert!(state::taken(&conn).unwrap().is_empty());
        assert!(state::bound_at(&conn, path).unwrap().is_none());
    }

    #[cfg(debug_assertions)]
    #[test]
    fn an_unreadable_removal_record_settles_at_a_scan_of_the_whole_folder_once_its_path_is_empty() {
        let (dir, folder, id) = removable();
        let root = dir.path().to_path_buf();
        write_note(&root, "other.md", "");
        folder.scan().unwrap();
        let other = landed(&folder, "other.md");
        folder
            .core
            .conn()
            .unwrap()
            .execute("DELETE FROM queue", [])
            .unwrap();
        let folder = stopped_at(folder, &root, "new.md", "crash-before-take-away");
        unreadable_taken(&folder);
        std::fs::remove_file(root.join("new.md")).unwrap();
        std::fs::remove_file(root.join("other.md")).unwrap();

        folder.scan().unwrap();
        past_the_grace(&folder, "other.md");
        folder.scan().unwrap();

        let deleted: Vec<String> = folder
            .core
            .queue()
            .unwrap()
            .into_iter()
            .filter(|write| write.kind == crate::model::WriteKind::DeleteItem)
            .filter_map(|write| write.item_id)
            .collect();
        assert_eq!(deleted, [other], "a bound file deleted by hand is deleted");
        let item = folder.core.get(&id).unwrap().unwrap();
        assert_eq!(item.state, crate::model::ItemState::Archived);
        let conn = folder.core.conn().unwrap();
        assert!(state::taken(&conn).unwrap().is_empty());
        assert!(state::bound_at(&conn, "new.md").unwrap().is_none());
    }

    #[cfg(debug_assertions)]
    fn settled_without_a_delete(folder: &Folder, id: &str, path: &str) {
        assert!(deletes_queued(folder).is_empty());
        let item = folder.core.get(id).unwrap().unwrap();
        assert_eq!(item.state, crate::model::ItemState::Archived);
        let conn = folder.core.conn().unwrap();
        assert!(
            state::taken(&conn).unwrap().is_empty(),
            "the removal never settles"
        );
        drop(conn);
        assert!(!held_in_status(folder, path));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_removal_stopped_before_the_move_aside_settles_once_its_file_moved_and_was_hard_linked() {
        let (dir, folder, id) = removable();
        let root = dir.path().to_path_buf();
        let folder = stopped_at(folder, &root, "new.md", "crash-before-take-away");
        if !births_kept(&root, "new.md") {
            return held_until_removed(&folder, &root, "new.md");
        }
        std::fs::rename(root.join("new.md"), root.join("moved.md")).unwrap();
        std::fs::hard_link(root.join("moved.md"), root.join("linked.md")).unwrap();

        folder.scan().unwrap();
        folder.scan().unwrap();

        settled_without_a_delete(&folder, &id, "new.md");
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_removal_stopped_before_the_move_aside_settles_once_its_file_moved_after_a_remount() {
        let (dir, folder, id) = removable();
        let root = dir.path().to_path_buf();
        let folder = stopped_at(folder, &root, "new.md", "crash-before-take-away");
        if !births_kept(&root, "new.md") {
            return held_until_removed(&folder, &root, "new.md");
        }
        let conn = folder.core.conn().unwrap();
        let mut bound = state::bound_at(&conn, "new.md").unwrap().unwrap();
        let key = bound.identity.clone().unwrap();
        let (device, rest) = key.split_once(':').unwrap();
        let device: u64 = device.parse().unwrap();
        bound.identity = Some(format!("{}:{rest}", device + 1));
        state::bind(&conn, &bound).unwrap();
        let (path, record) = state::taken(&conn).unwrap().pop().unwrap();
        let mut record = record.unwrap();
        assert_eq!(record.at.0, device);
        record.at.0 = device + 1;
        state::set_taken(&conn, &path, &record).unwrap();
        drop(conn);
        std::fs::rename(root.join("new.md"), root.join("moved.md")).unwrap();

        folder.scan().unwrap();
        folder.scan().unwrap();

        settled_without_a_delete(&folder, &id, "new.md");
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_removal_stopped_after_the_withdraw_keeps_its_binding_through_a_send_only_scan() {
        let (dir, folder, id) = removable();
        let root = dir.path().to_path_buf();
        let folder = stopped_at(folder, &root, "new.md", "crash-after-withdraw");

        folder.scan_keeping_files().unwrap();
        let conn = folder.core.conn().unwrap();
        let bound = state::bound_at(&conn, "new.md").unwrap();
        assert_eq!(bound.map(|bound| bound.item_id), Some(id.clone()));
        drop(conn);
        folder.scan().unwrap();
        folder.scan().unwrap();

        assert!(updates_and_deletes(&folder).is_empty());
        let conn = folder.core.conn().unwrap();
        assert!(state::taken(&conn).unwrap().is_empty());
        let bound = state::bound_at(&conn, "new.md").unwrap();
        assert_eq!(bound.is_some(), root.join("new.md").exists());
    }

    #[cfg(debug_assertions)]
    const REPLACEMENT: &str = "---\ntitle: new\nstate: archived\n---\nreplacement text\n";

    #[cfg(debug_assertions)]
    fn during_the_removal(
        root: &Path,
        change: impl FnOnce(&Path) + Send + 'static,
    ) -> std::thread::JoinHandle<()> {
        const POINT: &str = "folder-take-away-recorded";
        crate::fault::arm(POINT);
        let root = root.to_path_buf();
        std::thread::spawn(move || {
            while crate::fault::waiting(POINT) == 0 {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            change(&root);
            crate::fault::release(POINT);
        })
    }

    #[cfg(debug_assertions)]
    fn renamed_over(root: &Path, from: &str, to: &str) {
        std::fs::write(root.join(from), REPLACEMENT).unwrap();
        std::fs::rename(root.join(from), root.join(to)).unwrap();
    }

    #[cfg(debug_assertions)]
    fn sent_saying(folder: &Folder, text: &str) -> bool {
        updates_and_deletes(folder)
            .iter()
            .any(|(_, body)| body.contains(text))
    }

    #[cfg(debug_assertions)]
    fn removed_while(
        folder: &Folder,
        root: &Path,
        change: impl FnOnce(&Path) + Send + 'static,
    ) -> super::UnmatchedRemoved {
        let changer = during_the_removal(root, change);
        let done = folder.remove_unmatched(&["new.md".into()]).unwrap();
        changer.join().unwrap();
        done
    }

    #[cfg(debug_assertions)]
    fn held_as_another_file(folder: &Folder, done: &super::UnmatchedRemoved, id: &str) {
        assert!(done.removed.is_empty(), "{done:?}");
        assert!(
            kept_reasons(done)
                .iter()
                .any(|(path, why)| *path == "new.md" && why.contains("another file is at its path")),
            "{done:?}"
        );
        let conn = folder.core.conn().unwrap();
        let records = state::taken(&conn).unwrap();
        assert!(
            matches!(&records[..], [(path, Some(record))] if path == "new.md" && record.item_id == id),
            "{records:?}"
        );
        let bound = state::bound_at(&conn, "new.md").unwrap();
        assert_eq!(bound.map(|bound| bound.item_id).as_deref(), Some(id));
    }

    // The witnesses: `an_edit_in_place_during_a_removal_is_kept_and_sent` sends the edit, and
    // `a_later_delete_of_a_file_that_stayed_requires_a_confirmed_identity` queues the delete.
    #[cfg(debug_assertions)]
    #[test]
    fn a_file_renamed_over_the_one_a_removal_takes_is_held_and_its_delete_sends_nothing() {
        let (dir, folder, id) = removable();
        let root = dir.path().to_path_buf();

        let done = removed_while(&folder, &root, |root| {
            renamed_over(root, "new.md.saved", "new.md")
        });

        held_as_another_file(&folder, &done, &id);
        assert_eq!(
            std::fs::read_to_string(root.join("new.md")).unwrap(),
            REPLACEMENT
        );
        folder.scan().unwrap();
        assert!(
            !sent_saying(&folder, "replacement text"),
            "it sent the replacement"
        );
        assert!(held_saying(
            &folder,
            "new.md",
            "another file is at its path"
        ));
        std::fs::remove_file(root.join("new.md")).unwrap();
        scanned_past_the_grace(&folder, "new.md");
        assert!(deletes_queued(&folder).is_empty());
        let item = folder.core.get(&id).unwrap().unwrap();
        assert_eq!(item.state, crate::model::ItemState::Archived);
        let conn = folder.core.conn().unwrap();
        assert!(state::taken(&conn).unwrap().is_empty());
        assert!(state::bound_at(&conn, "new.md").unwrap().is_none());
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_file_deleted_and_made_again_while_a_removal_takes_it_is_held() {
        let (dir, folder, id) = removable();
        let root = dir.path().to_path_buf();

        // Linux gives the new file the freed inode at once unless the removal still holds it open.
        let done = removed_while(&folder, &root, |root| {
            std::fs::remove_file(root.join("new.md")).unwrap();
            std::fs::write(root.join("new.md"), REPLACEMENT).unwrap();
        });

        held_as_another_file(&folder, &done, &id);
        folder.scan().unwrap();
        assert!(
            !sent_saying(&folder, "replacement text"),
            "it sent the replacement"
        );
        assert!(held_in_status(&folder, "new.md"));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_file_made_again_under_another_case_while_a_removal_takes_it_is_held() {
        let (dir, folder, id) = removable();
        let root = dir.path().to_path_buf();
        std::fs::write(root.join("Case-probe"), "").unwrap();
        let folds_case = root.join("case-probe").exists();
        std::fs::remove_file(root.join("Case-probe")).unwrap();
        if !folds_case {
            return;
        }

        // APFS keeps the old name's case on a rename over it, so the new name comes from a new file.
        let done = removed_while(&folder, &root, |root| {
            std::fs::remove_file(root.join("new.md")).unwrap();
            std::fs::write(root.join("New.md"), REPLACEMENT).unwrap();
        });

        held_as_another_file(&folder, &done, &id);
        assert!(
            std::fs::read_dir(&root)
                .unwrap()
                .any(|entry| entry.unwrap().file_name() == "New.md")
        );
        folder.scan().unwrap();
        folder.scan().unwrap();
        assert!(
            !sent_saying(&folder, "replacement text"),
            "it sent the replacement"
        );
        assert!(
            folder
                .core
                .queue()
                .unwrap()
                .iter()
                .all(|write| write.kind != crate::model::WriteKind::CreateItem),
            "it took the replacement as a new file"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("new.md")).unwrap(),
            REPLACEMENT
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    fn an_edit_in_place_during_a_removal_is_kept_and_sent() {
        let (dir, folder, id) = removable();
        let root = dir.path().to_path_buf();

        let done = removed_while(&folder, &root, |root| {
            use std::io::Write as _;
            std::fs::OpenOptions::new()
                .append(true)
                .open(root.join("new.md"))
                .unwrap()
                .write_all(b"edited in place\n")
                .unwrap();
        });

        assert!(done.removed.is_empty(), "{done:?}");
        assert_eq!(
            kept_reasons(&done),
            [("new.md", "it changed while it was being removed")]
        );
        {
            let conn = folder.core.conn().unwrap();
            assert!(state::taken(&conn).unwrap().is_empty());
            let bound = state::bound_at(&conn, "new.md").unwrap();
            assert_eq!(bound.map(|bound| bound.item_id), Some(id));
        }
        folder.scan().unwrap();
        assert!(
            sent_saying(&folder, "edited in place"),
            "{:?}",
            updates_and_deletes(&folder)
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_second_removal_of_a_held_path_keeps_the_record_of_the_first() {
        let (dir, folder, id) = removable();
        let root = dir.path().to_path_buf();
        let folder = stopped_at(folder, &root, "new.md", "crash-before-take-away");
        let recorded = state::taken(&folder.core.conn().unwrap()).unwrap();
        let bytes = std::fs::read(root.join("new.md")).unwrap();
        std::fs::write(root.join("new.md.saved"), &bytes).unwrap();
        std::fs::rename(root.join("new.md.saved"), root.join("new.md")).unwrap();

        let done = folder.remove_unmatched(&["new.md".into()]).unwrap();

        assert!(done.removed.is_empty(), "{done:?}");
        assert!(root.join("new.md").is_file());
        assert_eq!(
            state::taken(&folder.core.conn().unwrap()).unwrap(),
            recorded
        );
        assert!(held_in_status(&folder, "new.md"));
        let bound = state::bound_at(&folder.core.conn().unwrap(), "new.md").unwrap();
        assert_eq!(bound.map(|bound| bound.item_id), Some(id));
    }

    #[cfg(debug_assertions)]
    fn left_the_query(replaced: bool) -> (super::super::test_support::ScannedDir, Folder, String) {
        let (dir, folder) = scanned_folder_with(
            serde_json::json!({ "query": { "state": ["active"] } }),
            None,
        );
        std::fs::write(dir.path().join("a.md"), "---\ntitle: a\n---\nbody\n").unwrap();
        folder.scan().unwrap();
        let id = landed(&folder, "a.md");
        folder.pull().unwrap();
        set_item_state(&folder, &id, "archived");
        let changer = replaced.then(|| {
            during_the_removal(dir.path(), |root| renamed_over(root, "a.md.saved", "a.md"))
        });
        let pulled = folder.pull().unwrap();
        if let Some(changer) = changer {
            changer.join().unwrap();
            assert!(
                pulled.flagged.iter().any(|flagged| flagged.path == "a.md"
                    && flagged.reason.contains("another file is at its path")),
                "{pulled:?}"
            );
        } else {
            assert_eq!(pulled.removed, 1, "{pulled:?}");
        }
        set_item_state(&folder, &id, "active");
        super::super::test_support::changed_elsewhere(&folder, &id, "changed elsewhere\n");
        (dir, folder, id)
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_pull_writes_at_a_path_its_removal_left_empty() {
        let (dir, folder, _) = left_the_query(false);

        folder.pull().unwrap();

        let text = std::fs::read_to_string(dir.path().join("a.md")).unwrap();
        assert!(text.contains("changed elsewhere"), "{text}");
    }

    // The witness is `a_pull_writes_at_a_path_its_removal_left_empty`.
    #[cfg(debug_assertions)]
    #[test]
    fn a_pull_writes_nothing_at_a_path_a_removal_holds() {
        let (dir, folder, id) = left_the_query(true);
        assert_eq!(state::taken(&folder.core.conn().unwrap()).unwrap().len(), 1);

        let pulled = folder.pull().unwrap();

        assert_eq!(
            std::fs::read_to_string(dir.path().join("a.md")).unwrap(),
            REPLACEMENT
        );
        assert!(
            pulled.flagged.iter().any(|flagged| flagged.path == "a.md"
                && flagged.reason.contains("has not settled a removal")),
            "{pulled:?}"
        );
        let bound = state::bound_at(&folder.core.conn().unwrap(), "a.md").unwrap();
        assert_eq!(bound.map(|bound| bound.item_id), Some(id));
        assert!(held_in_status(&folder, "a.md"));
        folder.scan().unwrap();
        assert!(
            !sent_saying(&folder, "replacement text"),
            "it sent the replacement"
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_removal_record_ends_with_its_binding() {
        let (_dir, folder, id) = removable();
        let conn = folder.core.conn().unwrap();
        let row = state::bound_at(&conn, "new.md").unwrap().unwrap();
        let record = state::Taken {
            item_id: id,
            at: (1, 2),
            born: None,
        };
        let recorded = |conn: &rusqlite::Connection| !state::taken(conn).unwrap().is_empty();

        state::set_taken(&conn, "new.md", &record).unwrap();
        state::bind(&conn, &row).unwrap();
        assert!(recorded(&conn), "binding the same item again ended it");

        let another = state::Bound {
            item_id: "01a00000-0000-7000-8000-0000000000c2".into(),
            ..row.clone()
        };
        state::bind(&conn, &another).unwrap();
        assert!(!recorded(&conn), "binding another item kept it");

        state::set_taken(&conn, "new.md", &record).unwrap();
        state::unbind(&conn, "new.md").unwrap();
        assert!(!recorded(&conn), "unbinding kept it");
    }

    #[cfg(debug_assertions)]
    #[test]
    fn an_unreadable_removal_record_never_holds_or_ends_another_item_at_its_path() {
        use super::super::PLACEMENT_EDGE;
        let (dir, folder, a) = removable();
        let root = dir.path().to_path_buf();
        let folder = stopped_at(folder, &root, "new.md", "crash-before-take-away");
        if !births_kept(&root, "new.md") {
            return;
        }
        unreadable_taken(&folder);
        std::fs::rename(root.join("new.md"), root.join("moved.md")).unwrap();
        folder.scan().unwrap();
        {
            let conn = folder.core.conn().unwrap();
            let bound = state::bound_at(&conn, "moved.md").unwrap();
            assert_eq!(bound.map(|bound| bound.item_id), Some(a));
            assert!(
                state::taken(&conn).unwrap().is_empty(),
                "the record outlived its binding"
            );
        }
        let b = "01a00000-0000-7000-8000-0000000000c1";
        {
            let conn = folder.core.conn().unwrap();
            crate::store::upsert_item(
                &conn,
                &crate::store::testing::note(b, "new", "B's body", "2026-01-01T00:00:00Z"),
                None,
                &Default::default(),
            )
            .unwrap();
            let mut edge = crate::store::testing::wire_edge(
                &format!("{b}-place"),
                b,
                &folder.folder,
                PLACEMENT_EDGE,
            );
            edge.properties
                .insert("path".into(), serde_json::json!("new.md"));
            crate::store::put_server_edge(&conn, &edge).unwrap();
        }
        folder.pull().unwrap();
        let bound = state::bound_at(&folder.core.conn().unwrap(), "new.md").unwrap();
        assert_eq!(bound.map(|bound| bound.item_id).as_deref(), Some(b));

        folder.scan().unwrap();
        assert!(!held_in_status(&folder, "new.md"));
        std::fs::remove_file(root.join("new.md")).unwrap();
        scanned_past_the_grace(&folder, "new.md");

        assert_eq!(
            deletes_queued(&folder).len(),
            1,
            "the delete of B's file was not sent"
        );
    }
}
