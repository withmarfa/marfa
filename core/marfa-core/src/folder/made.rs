use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::directory::{Directory, FileType, MadeDirectory};
use crate::lock::{DIRECTORY_LOCK, Handle, WriterLock};

#[derive(Default)]
pub(super) struct Made {
    pub(super) directories: Vec<MadeDirectory>,
    state: Option<(Directory, HashSet<PathBuf>)>,
    pub(super) lock: Option<Arc<WriterLock>>,
}

impl Made {
    pub(super) fn holding(&mut self, state: &Directory, lock_there: bool) {
        let store = state.entry_kind(Path::new("core.sqlite"));
        if !matches!(&store, Err(error) if error.kind() == std::io::ErrorKind::NotFound) {
            return;
        }
        if let Ok(mut held) = inventory(state) {
            if !lock_there {
                held.remove(Path::new(DIRECTORY_LOCK));
            }
            self.state = Some((state.clone(), held));
        }
    }

    pub(super) fn take_back(self) {
        let Made {
            directories,
            state,
            lock,
        } = self;
        if let (Some((state, held)), Some(lock)) = (&state, &lock)
            && lock.handle() == Handle::Writer
            && remove_new(state, Path::new(""), held).is_ok()
            && !held.contains(Path::new(DIRECTORY_LOCK))
        {
            let _ = state.unlink(Path::new(DIRECTORY_LOCK));
        }
        drop(lock);
        for made in directories.iter().rev() {
            let _ = made.take_back();
        }
    }
}

fn inventory(directory: &Directory) -> std::io::Result<HashSet<PathBuf>> {
    let mut held = HashSet::new();
    let mut pending = vec![(directory.clone(), PathBuf::new())];
    while let Some((directory, at)) = pending.pop() {
        for name in directory.entries()? {
            let name = Path::new(&name);
            if directory.entry_kind(name)? == FileType::Directory {
                pending.push((directory.child(name, false)?, at.join(name)));
            }
            held.insert(at.join(name));
        }
    }
    Ok(held)
}

fn remove_new(directory: &Directory, at: &Path, held: &HashSet<PathBuf>) -> std::io::Result<()> {
    for name in directory.entries()? {
        let name = Path::new(&name);
        let path = at.join(name);
        if path == Path::new(DIRECTORY_LOCK) {
            continue;
        }
        if directory.entry_kind(name)? == FileType::Directory {
            let child = directory.child(name, false)?;
            remove_new(&child, &path, held)?;
            if !held.contains(&path) {
                directory.remove_dir(name, &child)?;
            }
        } else if !held.contains(&path) {
            directory.unlink(name)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_store_another_add_holds_is_not_taken_back() {
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let path = temp.path().join(super::super::STATE_DIR);
        std::fs::create_dir(&path).unwrap();
        let state = Directory::open(&path).unwrap();
        let mut made = Made::default();
        made.holding(&state, false);
        let holder = crate::Core::open_directory(&state, &path.join("core.sqlite"), None).unwrap();
        made.lock = Some(Arc::new(crate::Core::claim_directory(&state).unwrap()));
        assert_eq!(made.lock.as_ref().unwrap().handle(), Handle::Reader);
        made.take_back();
        assert!(path.join("core.sqlite").is_file());
        assert!(path.join(DIRECTORY_LOCK).is_file());
        drop(holder);

        // The witness: holding the lock itself, a failed add removes what
        // the directory did not hold before.
        let made = Made {
            state: Some((state.clone(), HashSet::new())),
            lock: Some(Arc::new(crate::Core::claim_directory(&state).unwrap())),
            ..Made::default()
        };
        assert_eq!(made.lock.as_ref().unwrap().handle(), Handle::Writer);
        made.take_back();
        assert!(state.entries().unwrap().is_empty(), "{:?}", state.entries());
    }

    #[test]
    fn a_store_another_add_made_and_released_first_is_not_taken_back() {
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let path = temp.path().join(super::super::STATE_DIR);
        std::fs::create_dir(&path).unwrap();
        let state = Directory::open(&path).unwrap();
        drop(crate::Core::open_directory(&state, &path.join("core.sqlite"), None).unwrap());
        let mut made = Made::default();
        let lock_there = state.entry_kind(Path::new(DIRECTORY_LOCK)).is_ok();
        made.lock = Some(Arc::new(crate::Core::claim_directory(&state).unwrap()));
        made.holding(&state, lock_there);
        made.take_back();
        assert!(path.join("core.sqlite").exists());
    }
}
