use std::{fs::File, io, ops::Deref};

#[cfg(unix)]
#[path = "directory_unix.rs"]
mod implementation;
#[cfg(not(unix))]
#[path = "directory_unsupported.rs"]
mod implementation;

pub(crate) use implementation::{Directory, FileType, MadeDirectory, Mode, OFlags};

#[derive(Clone, Debug)]
pub struct Metadata {
    found: std::fs::Metadata,
    // Nanoseconds since the epoch, and none where the file system keeps no birth time.
    pub born: Option<u128>,
}

impl Metadata {
    pub fn of(file: &File) -> io::Result<Metadata> {
        let found = file.metadata()?;
        let born = born(file, &found).filter(|nanos| *nanos > 0);
        Ok(Metadata { found, born })
    }

    #[cfg(test)]
    pub(crate) fn at(path: &std::path::Path) -> io::Result<Metadata> {
        Metadata::of(&File::open(path)?)
    }
}

impl Deref for Metadata {
    type Target = std::fs::Metadata;

    fn deref(&self) -> &std::fs::Metadata {
        &self.found
    }
}

// `created()` has no birth time under musl, which the released programs are built with: Rust 1.101 compiles
// its `statx` for glibc alone (library/std/src/sys/fs/unix.rs).
#[cfg(target_os = "linux")]
fn born(file: &File, _: &std::fs::Metadata) -> Option<u128> {
    use rustix::fs::{AtFlags, StatxFlags, statx};
    let found = statx(file, "", AtFlags::EMPTY_PATH, StatxFlags::BTIME).ok()?;
    if found.stx_mask & StatxFlags::BTIME.bits() == 0 {
        return None;
    }
    let seconds = u128::try_from(found.stx_btime.tv_sec).ok()?;
    Some(seconds * 1_000_000_000 + u128::from(found.stx_btime.tv_nsec))
}

#[cfg(not(target_os = "linux"))]
fn born(_: &File, found: &std::fs::Metadata) -> Option<u128> {
    let since = found.created().ok()?.duration_since(std::time::UNIX_EPOCH);
    Some(since.ok()?.as_nanos())
}

#[cfg(all(test, target_os = "linux", target_env = "gnu"))]
mod tests {
    use super::*;

    #[test]
    fn a_birth_time_is_the_one_the_standard_library_reads() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("note.md");
        std::fs::write(&file, b"note").unwrap();
        for path in [dir.path(), &file] {
            let found = Metadata::at(path).unwrap();
            let created = found.created().unwrap();
            let since = created.duration_since(std::time::UNIX_EPOCH).unwrap();
            assert_eq!(found.born, Some(since.as_nanos()));
        }
    }
}
