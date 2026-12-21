use std::cell::Cell;
use std::path::Path;

use super::identity::{self, Identity};
use super::registry::Registry;
use super::{Folder, STATE_DIR, elsewhere};
use crate::directory::Directory;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Seen {
    root: Identity,
    state: Identity,
    store: (u64, u64),
}

impl Seen {
    pub(super) fn opened(root: &Directory, state: &Directory, store: (u64, u64)) -> Option<Seen> {
        Some(Seen {
            root: identity::of(&root.metadata().ok()?)?,
            state: identity::of(&state.metadata().ok()?)?,
            store,
        })
    }

    fn at(dir: &Path) -> Option<Seen> {
        let root = Directory::open(dir).ok()?;
        let state = root.child(Path::new(STATE_DIR), false).ok()?;
        let store = state.entry_identity(Path::new("core.sqlite")).ok()?;
        Seen::opened(&root, &state, store)
    }

    fn same_remounted(&self, other: &Seen) -> bool {
        self.root.same_remounted(&other.root)
            && self.state.same_remounted(&other.state)
            && self.store.1 == other.store.1
    }

    #[cfg(test)]
    pub(super) fn fake(inode: u64) -> Seen {
        let identity = Identity::from_parts(1, inode, 1).expect("a birth time");
        Seen {
            root: identity,
            state: identity,
            store: (1, inode),
        }
    }
}

// What a watch opened, so a copy put at the path is not taken for the folder.
#[derive(Debug, Clone, Default)]
pub(super) struct Away {
    opened: Option<Seen>,
    store: Option<String>,
}

impl Away {
    pub(super) fn of(folder: &Folder) -> Away {
        Away {
            opened: Seen::opened(&folder.root_dir, &folder.state_dir, folder.store_mark),
            store: elsewhere::listed_store(&folder.core),
        }
    }

    pub(super) fn back(&self, dir: &Path, registry: Option<&Registry>) -> Option<Seen> {
        let there = Seen::at(dir)?;
        if self
            .opened
            .is_some_and(|opened| opened.same_remounted(&there))
        {
            return Some(there);
        }
        let key = there.root.key();
        let opened = self.opened.map(|opened| opened.root.key());
        let listed = registry?.read().ok()??;
        listed
            .iter()
            .any(|entry| {
                entry.dir == dir
                    && entry.root.as_deref() == Some(key.as_str())
                    && (entry.root != opened
                        || (entry.store.is_some() && entry.store != self.store))
            })
            .then_some(there)
    }
}

thread_local! {
    static EXPECTED: Cell<Option<Expected>> = const { Cell::new(None) };
}

#[derive(Clone, Copy)]
enum Expected {
    Seen(Seen),
    Refused,
}

struct Expecting;

impl Drop for Expecting {
    fn drop(&mut self) {
        EXPECTED.set(None);
    }
}

// Runs `open`, whose first folder open on this thread refuses a directory that is no longer `seen`; `None` when it refused.
pub(super) fn expecting<T>(seen: Seen, open: impl FnOnce() -> T) -> Option<T> {
    let _expecting = Expecting;
    EXPECTED.set(Some(Expected::Seen(seen)));
    let opened = open();
    match EXPECTED.get() {
        Some(Expected::Refused) => None,
        _ => Some(opened),
    }
}

// Read where a folder is opened, before its store is: a watch taking back its directory opens nothing put in its place.
pub(super) fn refuses(now: Option<Seen>) -> bool {
    match EXPECTED.get() {
        Some(Expected::Seen(seen)) => {
            let refused = now != Some(seen);
            EXPECTED.set(refused.then_some(Expected::Refused));
            refused
        }
        _ => false,
    }
}

pub(super) fn admitted_at(dir: &Path) -> Option<String> {
    Registry::located()?
        .read()
        .ok()??
        .into_iter()
        .find(|entry| entry.dir == dir)?
        .root
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directory::Directory;
    use crate::folder::registry::root_identity;
    use crate::folder::{STATE_DIR, settings_file};

    fn bound_folder(dir: &Path) {
        bound_to(dir, "01a00000-0000-7000-8000-000000000001");
    }

    fn bound_to(dir: &Path, folder: &str) {
        std::fs::create_dir_all(dir.join(STATE_DIR)).unwrap();
        let core = crate::Core::open(dir.join(STATE_DIR).join("core.sqlite"), None).unwrap();
        settings_file::bind(&core, folder).unwrap();
        super::super::elsewhere::store_id(&core).unwrap();
    }

    fn listing(registry: &Registry, dir: &Path) {
        let root = root_identity(&Directory::open(dir).unwrap());
        let entry = serde_json::json!({
            "folders": [{ "dir": dir, "folder": "f", "root": root }]
        });
        std::fs::write(registry.path(), entry.to_string()).unwrap();
    }

    fn listing_store(registry: &Registry, dir: &Path) {
        let core = crate::Core::open(dir.join(STATE_DIR).join("core.sqlite"), None).unwrap();
        let store = super::super::elsewhere::listed_store(&core).unwrap();
        let root = root_identity(&Directory::open(dir).unwrap());
        let entry = serde_json::json!({
            "folders": [{ "dir": dir, "folder": "f", "store": store, "root": root }]
        });
        std::fs::write(registry.path(), entry.to_string()).unwrap();
    }

    #[test]
    fn only_the_directory_it_opened_or_one_listed_again_is_back() {
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let dir = temp.path().join("notes");
        let registry = Registry::at(temp.path().join("folders.json"));
        bound_folder(&dir);
        listing(&registry, &dir);
        let away = Away::of(&Folder::open(&dir, None).unwrap());
        assert!(
            away.back(&dir, Some(&registry)).is_some(),
            "the witness: it is here"
        );

        let moved = temp.path().join("moved");
        std::fs::rename(&dir, &moved).unwrap();
        assert!(
            !away.back(&dir, Some(&registry)).is_some(),
            "nothing is at the path"
        );

        std::fs::create_dir(&dir).unwrap();
        assert!(
            !away.back(&dir, None).is_some(),
            "an empty directory took its place"
        );
        std::fs::remove_dir(&dir).unwrap();
        bound_folder(&dir);
        assert!(
            !away.back(&dir, Some(&registry)).is_some(),
            "a copy at the path the registry does not list"
        );
        listing(&registry, &dir);
        assert!(
            away.back(&dir, Some(&registry)).is_some(),
            "a folder added again"
        );

        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::rename(&moved, &dir).unwrap();
        assert!(
            away.back(&dir, None).is_some(),
            "the directory it opened returned"
        );
    }

    #[test]
    fn a_directory_whose_state_was_replaced_is_not_back_until_another_folder_is_listed_there() {
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let dir = temp.path().join("notes");
        let registry = Registry::at(temp.path().join("folders.json"));
        bound_folder(&dir);
        listing_store(&registry, &dir);
        let opened = Folder::open(&dir, None).unwrap();
        let away = Away::of(&opened);
        assert!(
            away.back(&dir, Some(&registry)).is_some(),
            "the witness: it is here"
        );

        std::fs::rename(dir.join(STATE_DIR), temp.path().join("state")).unwrap();
        bound_to(&dir, "01a00000-0000-7000-8000-000000000002");
        assert!(opened.root_gone().is_some(), "the watch would let it go");
        assert!(
            !away.back(&dir, Some(&registry)).is_some(),
            "another folder's state under the same directory"
        );

        listing_store(&registry, &dir);
        assert!(
            away.back(&dir, Some(&registry)).is_some(),
            "the folder in that state added again"
        );
    }

    #[test]
    fn a_copy_of_the_folder_listed_again_at_the_path_is_back() {
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let dir = temp.path().join("notes");
        let registry = Registry::at(temp.path().join("folders.json"));
        bound_folder(&dir);
        listing_store(&registry, &dir);
        let away = Away::of(&Folder::open(&dir, None).unwrap());

        let moved = temp.path().join("moved");
        std::fs::rename(&dir, &moved).unwrap();
        let copied = std::process::Command::new("cp")
            .arg("-R")
            .arg(&moved)
            .arg(&dir)
            .status()
            .unwrap();
        assert!(copied.success());
        assert!(
            !away.back(&dir, Some(&registry)).is_some(),
            "the witness: a copy the registry does not list"
        );

        listing_store(&registry, &dir);
        assert!(
            away.back(&dir, Some(&registry)).is_some(),
            "the copy added again, with the same store"
        );
    }
}
