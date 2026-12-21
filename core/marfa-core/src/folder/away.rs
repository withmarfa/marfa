use std::path::Path;

use super::Folder;
use super::identity::{self, Identity};
use super::registry::Registry;

// What a watch opened, so a copy put at the path is not taken for the folder.
#[derive(Debug, Clone, Default)]
pub(super) struct Away {
    opened: Option<Identity>,
}

impl Away {
    pub(super) fn of(folder: &Folder) -> Away {
        Away {
            opened: folder
                .root_dir
                .metadata()
                .ok()
                .and_then(|metadata| identity::of(&metadata)),
        }
    }

    pub(super) fn back(&self, dir: &Path, registry: Option<&Registry>) -> bool {
        let Some(there) = std::fs::metadata(dir)
            .ok()
            .and_then(|metadata| identity::of(&metadata))
        else {
            return false;
        };
        if self
            .opened
            .is_some_and(|opened| opened.same_remounted(&there))
        {
            return true;
        }
        let key = there.key();
        registry
            .and_then(|registry| registry.read().ok().flatten())
            .is_some_and(|listed| {
                listed
                    .iter()
                    .any(|entry| entry.dir == dir && entry.root.as_deref() == Some(key.as_str()))
            })
    }
}

// The identity of the directory the registry lists at `dir`, where it lists one.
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
        std::fs::create_dir_all(dir.join(STATE_DIR)).unwrap();
        let core = crate::Core::open(dir.join(STATE_DIR).join("core.sqlite"), None).unwrap();
        settings_file::bind(&core, "01a00000-0000-7000-8000-000000000001").unwrap();
    }

    fn listing(registry: &Registry, dir: &Path) {
        let root = root_identity(&Directory::open(dir).unwrap());
        let entry = serde_json::json!({
            "folders": [{ "dir": dir, "folder": "f", "root": root }]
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
        assert!(away.back(&dir, Some(&registry)), "the witness: it is here");

        let moved = temp.path().join("moved");
        std::fs::rename(&dir, &moved).unwrap();
        assert!(!away.back(&dir, Some(&registry)), "nothing is at the path");

        std::fs::create_dir(&dir).unwrap();
        assert!(!away.back(&dir, None), "an empty directory took its place");
        std::fs::remove_dir(&dir).unwrap();
        bound_folder(&dir);
        assert!(
            !away.back(&dir, Some(&registry)),
            "a copy at the path the registry does not list"
        );
        listing(&registry, &dir);
        assert!(away.back(&dir, Some(&registry)), "a folder added again");

        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::rename(&moved, &dir).unwrap();
        assert!(away.back(&dir, None), "the directory it opened returned");
    }
}
