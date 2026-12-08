//! A test's own folder, removed when the test ends, whether it passes or not.

use std::ffi::OsStr;
use std::ops::Deref;
use std::path::{Path, PathBuf};

pub struct Scratch {
    path: PathBuf,
    _folder: tempfile::TempDir,
}

pub fn scratch(prefix: &str) -> Scratch {
    let folder = tempfile::Builder::new().prefix(prefix).tempdir().unwrap();
    Scratch {
        path: folder.path().to_path_buf(),
        _folder: folder,
    }
}

/// Real by the time the code under test checks it: macOS's temporary folder is reached through a link.
pub fn canonical(prefix: &str) -> Scratch {
    let mut folder = scratch(prefix);
    folder.path = std::fs::canonicalize(&folder.path).unwrap();
    folder
}

impl Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.path
    }
}

impl AsRef<Path> for Scratch {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

impl AsRef<OsStr> for Scratch {
    fn as_ref(&self) -> &OsStr {
        self.path.as_os_str()
    }
}
