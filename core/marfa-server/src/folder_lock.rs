//! The folder's own descriptor is locked first, before anything in it is made or changed, and
//! every write goes through it, so a folder renamed or replaced at its path takes no write meant
//! for the one that was locked.
//! The lock file inside is the only lock another machine sees on a network share. A lease file
//! beside it names the server that took the folder last, which shows a lock a share dropped.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use rustix::fs::{AtFlags, Mode, OFlags};
use rustix::io::Errno;
use uuid::Uuid;

use crate::server_lock::{self, Untaken};

pub const LOCK: &str = ".server-lock";
pub const LEASE: &str = ".server-lease";
pub const LEASE_NEW: &str = ".server-lease.new";
const LEASE_READ_LIMIT: u64 = 128;

/// Opens the folder at `path` as the descriptor its lock and writes go through. A FIFO planted
/// there would block the open.
pub fn open_dir(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NONBLOCK)
        .open(path)
}

#[cfg(feature = "test-hooks")]
pub mod stated {
    use std::fs::File;
    use std::path::{Path, PathBuf};
    use std::sync::OnceLock;

    static NO_LOCKS: OnceLock<PathBuf> = OnceLock::new();
    static NETWORK_SHARE: OnceLock<PathBuf> = OnceLock::new();

    pub fn set(no_locks: Option<&Path>, network_share: Option<&Path>) {
        for (held, named) in [(&NO_LOCKS, no_locks), (&NETWORK_SHARE, network_share)] {
            if let Some(named) = named {
                let _ = held.set(named.to_path_buf());
            }
        }
    }

    pub(crate) fn takes_no_locks(file: &File) -> bool {
        within(file, NO_LOCKS.get())
    }

    pub(super) fn on_a_network_share(file: &File) -> bool {
        within(file, NETWORK_SHARE.get())
    }

    /// Resolved at each look: the folder may be made after the server starts.
    fn within(file: &File, root: Option<&PathBuf>) -> bool {
        let Some(root) = root.and_then(|root| root.canonicalize().ok()) else {
            return false;
        };
        path_of(file).is_some_and(|path| path.starts_with(root))
    }

    #[cfg(target_os = "macos")]
    fn path_of(file: &File) -> Option<PathBuf> {
        use std::os::unix::ffi::OsStringExt as _;
        let name = rustix::fs::getpath(file).ok()?;
        Some(std::ffi::OsString::from_vec(name.into_bytes()).into())
    }

    #[cfg(not(target_os = "macos"))]
    fn path_of(file: &File) -> Option<PathBuf> {
        use std::os::fd::AsRawFd as _;
        std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).ok()
    }
}

pub fn shared(dir: &File) -> Option<String> {
    #[cfg(feature = "test-hooks")]
    if stated::on_a_network_share(dir) {
        return Some("nfs".into());
    }
    let found = rustix::fs::fstatfs(dir).ok()?;
    shared_by(&found)
}

#[cfg(target_os = "macos")]
fn shared_by(found: &rustix::fs::StatFs) -> Option<String> {
    #[cfg(test)]
    if let Some(named) = SHARED.with_borrow(Clone::clone) {
        return Some(named);
    }
    if found.f_flags & libc::MNT_LOCAL as u32 != 0 {
        return None;
    }
    let name: Vec<u8> = found
        .f_fstypename
        .iter()
        .take_while(|byte| **byte != 0)
        .map(|byte| *byte as u8)
        .collect();
    Some(String::from_utf8_lossy(&name).into_owned())
}

#[cfg(not(target_os = "macos"))]
fn shared_by(found: &rustix::fs::StatFs) -> Option<String> {
    #[cfg(test)]
    if let Some(named) = SHARED.with_borrow(Clone::clone) {
        return Some(named);
    }
    // f_type is i32, u32 or i64 by target; every magic number fits in 32 bits.
    #[allow(clippy::unnecessary_cast, reason = "f_type is u32 on some targets")]
    let kind = found.f_type as u32;
    if local_on_linux(kind) {
        return None;
    }
    Some(linux_named(kind))
}

#[cfg(any(test, not(target_os = "macos")))]
fn linux_named(kind: u32) -> String {
    match kind {
        0x6969 => "nfs".into(),
        0xFE53_4D42 => "smb2".into(),
        0xFF53_4D42 => "cifs".into(),
        0x6573_5546 => "fuse".into(),
        _ => format!("type {kind:#x}"),
    }
}

#[cfg(any(test, not(target_os = "macos")))]
fn local_on_linux(kind: u32) -> bool {
    // ext2, ext3 and ext4; XFS; Btrfs; tmpfs; ZFS; overlayfs, a container's own; F2FS; bcachefs.
    const LOCAL: [u32; 8] = [
        0xEF53,
        0x5846_5342,
        0x9123_683E,
        0x0102_1994,
        0x2FC1_2FC1,
        0x794C_7630,
        0xF2F5_2010,
        0xCA45_1A4E,
    ];
    LOCAL.contains(&kind)
}

#[cfg(test)]
thread_local! {
    static SHARED: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub fn on_a_network_share<T>(run: impl FnOnce() -> T) -> T {
    SHARED.set(Some("nfs".into()));
    let ran = run();
    SHARED.set(None);
    ran
}

#[cfg(test)]
thread_local! {
    static REMOVED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub fn as_removed<T>(run: impl FnOnce() -> T) -> T {
    REMOVED.set(true);
    let ran = run();
    REMOVED.set(false);
    ran
}

#[derive(Debug)]
pub struct DirLocked {
    dir: File,
    shared: Option<String>,
    /// On a network share the descriptor may take no lock.
    locked: bool,
}

/// Locks the folder `dir`. Nothing in it is read or changed; a refusal hands `dir` back.
pub fn lock_dir(dir: File) -> Result<DirLocked, (Untaken, File)> {
    let shared = shared(&dir);
    let untaken = match server_lock::try_lock(&dir) {
        Ok(()) => {
            return Ok(DirLocked {
                dir,
                shared,
                locked: true,
            });
        }
        Err(TryLockError::WouldBlock) => Untaken::Held,
        Err(TryLockError::Error(error)) if server_lock::unsupported(&error) => {
            Untaken::Unsupported(error)
        }
        // The lock file alone keeps other servers out of a share.
        Err(TryLockError::Error(_)) if shared.is_some() => {
            return Ok(DirLocked {
                dir,
                shared,
                locked: false,
            });
        }
        Err(TryLockError::Error(error)) => {
            Untaken::Refused(format!("could not be locked: {error}"))
        }
    };
    Err((untaken, dir))
}

impl DirLocked {
    pub fn dir(&self) -> &File {
        &self.dir
    }

    pub fn with_file(self) -> Result<Held, Untaken> {
        let file = server_lock::take_in(&self.dir, LOCK, server_lock::me()).map_err(|untaken| {
            match untaken {
                Untaken::Refused(why) => Untaken::Refused(format!("its lock file {why}")),
                other => other,
            }
        })?;
        let token = Uuid::now_v7().to_string();
        write_lease(&self.dir, &token).map_err(|error| {
            Untaken::Refused(format!("its lease file could not be written: {error}"))
        })?;
        Ok(Held {
            dir: self.dir,
            lock: Some(Locked {
                file: Mutex::new(file),
                token,
                shared: self.shared,
                locked: self.locked,
            }),
            unlocked: None,
            note: Mutex::new(None),
        })
    }
}

// A temporary name and a rename, so a reader sees a whole token or none.
fn write_lease(dir: &File, token: &str) -> io::Result<()> {
    match rustix::fs::unlinkat(dir, LEASE_NEW, AtFlags::empty()) {
        Ok(()) | Err(Errno::NOENT) => {}
        Err(error) => return Err(error.into()),
    }
    let mut file = File::from(rustix::fs::openat(
        dir,
        LEASE_NEW,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_raw_mode(0o600),
    )?);
    file.write_all(token.as_bytes())?;
    file.sync_all()?;
    drop(file);
    rustix::fs::renameat(dir, LEASE_NEW, dir, LEASE)?;
    dir.sync_all()
}

enum Lease {
    Ours,
    Other,
    Missing,
    Unread(io::Error),
}

// Opened afresh each time: an open revalidates what a network client cached, a held
// descriptor does not.
fn lease_in(dir: &File, token: &str) -> Lease {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = match rustix::fs::openat(dir, LEASE, flags, Mode::empty()) {
        Ok(file) => File::from(file),
        Err(Errno::NOENT) => return Lease::Missing,
        Err(error) => return Lease::Unread(error.into()),
    };
    let mut found = Vec::new();
    match file.take(LEASE_READ_LIMIT).read_to_end(&mut found) {
        Ok(_) if found == token.as_bytes() => Lease::Ours,
        Ok(_) => Lease::Other,
        Err(error) => Lease::Unread(error),
    }
}

#[derive(Debug)]
pub struct Held {
    dir: File,
    lock: Option<Locked>,
    unlocked: Option<String>,
    note: Mutex<Option<String>>,
}

#[derive(Debug)]
struct Locked {
    file: Mutex<File>,
    token: String,
    shared: Option<String>,
    locked: bool,
}

impl Locked {
    // Only a folder locked on a local file system shows that no other server holds it.
    fn unmended(&self, what: &str) -> Option<String> {
        if let Some(share) = &self.shared {
            return Some(format!(
                "its {what} was removed or replaced, and it is on a file system ({share}) whose \
                 locks may not reach every server that could open it"
            ));
        }
        (!self.locked).then(|| format!("its {what} was removed or replaced"))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Standing {
    Kept,
    /// The path names another folder, or none; `gone` where the held one was removed or its
    /// disk went away, so that a folder returned to the path may be taken again.
    Moved {
        gone: bool,
    },
    Lost(String),
}

fn same(found: &rustix::fs::Stat, other: &rustix::fs::Stat) -> bool {
    (found.st_dev, found.st_ino) == (other.st_dev, other.st_ino)
}

/// Whether the folder `dir` was removed, or its disk went away. Linux shows a removed folder
/// with no links; macOS keeps its link count while it is open, and only refuses a new entry in
/// it. The entry tried is `tmp`, which a disk store keeps in its folder anyway.
fn removed(dir: &File, own: &rustix::fs::Stat) -> bool {
    #[cfg(test)]
    if REMOVED.get() {
        return true;
    }
    if own.st_nlink == 0 {
        return true;
    }
    unreachable(rustix::fs::mkdirat(dir, "tmp", Mode::from_raw_mode(0o777)))
}

// A share whose host is down or silent is unreachable, not another folder.
fn unreachable(tried: Result<(), Errno>) -> bool {
    matches!(
        tried,
        Err(Errno::NOENT
            | Errno::IO
            | Errno::NXIO
            | Errno::NODEV
            | Errno::STALE
            | Errno::HOSTDOWN
            | Errno::HOSTUNREACH
            | Errno::TIMEDOUT)
    )
}

impl Held {
    pub fn unlocked(dir: File, why: String) -> Held {
        Held {
            dir,
            lock: None,
            unlocked: Some(why),
            note: Mutex::new(None),
        }
    }

    pub fn dir(&self) -> &File {
        &self.dir
    }

    pub fn unlocked_why(&self) -> Option<&str> {
        self.unlocked.as_deref()
    }

    pub fn shared(&self) -> Option<&str> {
        self.lock.as_ref().and_then(|lock| lock.shared.as_deref())
    }

    pub fn note(&self) -> Option<String> {
        self.note
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Whether the folder at `path` is this one, and holds the lock file and the lease this
    /// server holds. Opening the lock file again would drop its lock where locks are emulated
    /// by record locks, so the lease is a file of its own. A lock file or lease removed on a
    /// local file system is made again under the folder's lock. It blocks.
    pub fn check(&self, path: &Path) -> Standing {
        let Ok(own) = rustix::fs::fstat(&self.dir) else {
            return Standing::Moved { gone: true };
        };
        match rustix::fs::stat(path) {
            Ok(named) if same(&named, &own) => {}
            _ => {
                return Standing::Moved {
                    gone: removed(&self.dir, &own),
                };
            }
        }
        let Some(lock) = &self.lock else {
            return Standing::Kept;
        };
        let mut file = lock.file.lock().unwrap_or_else(PoisonError::into_inner);
        let mut mended = Vec::new();
        let held = rustix::fs::fstat(&*file);
        let named = rustix::fs::statat(&self.dir, LOCK, AtFlags::SYMLINK_NOFOLLOW);
        if !matches!((&held, &named), (Ok(held), Ok(named)) if same(held, named)) {
            if let Some(why) = lock.unmended("lock file") {
                return Standing::Lost(why);
            }
            match server_lock::take_in(&self.dir, LOCK, server_lock::me()) {
                Ok(taken) => {
                    *file = taken;
                    mended.push(
                        "its lock file was removed or replaced, and the server made it again"
                            .to_string(),
                    );
                }
                Err(Untaken::Held) => {
                    return Standing::Lost(
                        "another Marfa server holds the lock file that replaced its own".into(),
                    );
                }
                Err(Untaken::Unsupported(error)) => mended.push(format!(
                    "its lock file was replaced by one that could not be locked: {error}"
                )),
                Err(Untaken::Refused(why)) => {
                    mended.push(format!("its lock file was replaced, and {why}"));
                }
            }
        }
        match lease_in(&self.dir, &lock.token) {
            Lease::Ours => {}
            Lease::Other => {
                return Standing::Lost(
                    "its lease file names another holder, so another Marfa server took the \
                     folder, or the file system dropped this server's lock"
                        .into(),
                );
            }
            Lease::Unread(error) => {
                return Standing::Lost(format!(
                    "its lease file could not be read, so the folder may be unreachable: {error}"
                ));
            }
            Lease::Missing => {
                if let Some(why) = lock.unmended("lease file") {
                    return Standing::Lost(why);
                }
                if let Err(error) = write_lease(&self.dir, &lock.token) {
                    return Standing::Lost(format!(
                        "its lease file was removed, and could not be made again: {error}"
                    ));
                }
                mended.push("its lease file was removed, and the server made it again".into());
            }
        }
        if !mended.is_empty() {
            let mended = mended.join("; ");
            let mut note = self.note.lock().unwrap_or_else(PoisonError::into_inner);
            if note.as_deref() != Some(mended.as_str()) {
                tracing::warn!(folder = %path.display(), reason = %mended, "A folder's lock file changed under the server");
                *note = Some(mended);
            }
        }
        Standing::Kept
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server_lock::without_locks_answering;

    #[test]
    fn a_folder_another_holder_locked_is_held_even_within_one_process() {
        let dir = tempfile::tempdir().unwrap();
        let first = lock_dir(open_dir(dir.path()).unwrap()).unwrap();
        assert!(matches!(
            lock_dir(open_dir(dir.path()).unwrap()),
            Err((Untaken::Held, _))
        ));
        // A descriptor of the same open folder shares its lock, and closing it keeps the lock.
        drop(first.dir().try_clone().unwrap());
        assert!(matches!(
            lock_dir(open_dir(dir.path()).unwrap()),
            Err((Untaken::Held, _))
        ));
        drop(first);
        lock_dir(open_dir(dir.path()).unwrap()).unwrap();
    }

    #[test]
    fn a_folder_whose_lock_answers_that_locks_are_not_supported_is_never_taken() {
        let dir = tempfile::tempdir().unwrap();
        for code in [libc::ENOTSUP, libc::EOPNOTSUPP, libc::ENOLCK] {
            let answer = without_locks_answering(code, || lock_dir(open_dir(dir.path()).unwrap()));
            assert!(
                matches!(answer, Err((Untaken::Unsupported(_), _))),
                "{code}"
            );
        }
    }

    #[test]
    fn a_lock_file_removed_on_a_local_file_system_is_made_again_and_lost_on_a_share() {
        let dir = tempfile::tempdir().unwrap();
        let held = lock_dir(open_dir(dir.path()).unwrap())
            .unwrap()
            .with_file()
            .unwrap();
        assert_eq!(held.check(dir.path()), Standing::Kept);
        std::fs::remove_file(dir.path().join(LOCK)).unwrap();
        assert_eq!(held.check(dir.path()), Standing::Kept);
        assert!(dir.path().join(LOCK).is_file());
        assert!(
            held.note()
                .is_some_and(|note| note.contains("made it again"))
        );

        let other = tempfile::tempdir().unwrap();
        let shared = on_a_network_share(|| {
            lock_dir(open_dir(other.path()).unwrap())
                .unwrap()
                .with_file()
                .unwrap()
        });
        assert!(shared.shared().is_some());
        assert_eq!(shared.check(other.path()), Standing::Kept);
        std::fs::remove_file(other.path().join(LOCK)).unwrap();
        assert!(matches!(shared.check(other.path()), Standing::Lost(_)));
        assert!(!other.path().join(LOCK).exists());
    }

    #[test]
    fn a_container_overlay_and_other_local_linux_file_systems_are_local_and_shares_are_not() {
        for local in [0xEF53, 0x5846_5342, 0x794C_7630, 0xF2F5_2010, 0xCA45_1A4E] {
            assert!(local_on_linux(local), "{local:#x}");
        }
        // NFS, SMB2, CIFS, and FUSE, which Docker Desktop's and virtiofs shares use.
        for shared in [0x6969, 0xFE53_4D42, 0xFF53_4D42, 0x6573_5546] {
            assert!(!local_on_linux(shared), "{shared:#x}");
        }
    }

    #[test]
    fn a_linux_network_file_system_is_named_and_an_unknown_one_keeps_its_number() {
        for (kind, name) in [
            (0x6969, "nfs"),
            (0xFE53_4D42, "smb2"),
            (0xFF53_4D42, "cifs"),
            (0x6573_5546, "fuse"),
        ] {
            assert_eq!(linux_named(kind), name, "{kind:#x}");
        }
        assert_eq!(linux_named(0x1234_5678), "type 0x12345678");
    }

    #[test]
    fn a_folder_renamed_is_moved_and_one_removed_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("area");
        std::fs::create_dir(&path).unwrap();
        let held = lock_dir(open_dir(&path).unwrap())
            .unwrap()
            .with_file()
            .unwrap();
        std::fs::rename(&path, dir.path().join("moved")).unwrap();
        assert_eq!(held.check(&path), Standing::Moved { gone: false });
        std::fs::create_dir(&path).unwrap();
        assert_eq!(held.check(&path), Standing::Moved { gone: false });
        std::fs::remove_dir_all(dir.path().join("moved")).unwrap();
        assert_eq!(held.check(&path), Standing::Moved { gone: true });
    }

    fn taken(path: &Path) -> Held {
        lock_dir(open_dir(path).unwrap())
            .unwrap()
            .with_file()
            .unwrap()
    }

    #[test]
    fn a_lock_a_share_dropped_is_found_once_another_server_takes_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let first = taken(dir.path());
        first.dir().unlock().unwrap();
        first
            .lock
            .as_ref()
            .unwrap()
            .file
            .lock()
            .unwrap()
            .unlock()
            .unwrap();
        // The witness: with nothing holding the folder, the lock files and their names still agree.
        assert_eq!(first.check(dir.path()), Standing::Kept);

        let second = taken(dir.path());
        match first.check(dir.path()) {
            Standing::Lost(why) => assert!(why.contains("another Marfa server"), "{why}"),
            other => panic!("{other:?}"),
        }
        assert_eq!(second.check(dir.path()), Standing::Kept);
    }

    #[test]
    fn a_lease_another_token_replaced_is_lost_on_every_file_system() {
        let dir = tempfile::tempdir().unwrap();
        let held = taken(dir.path());
        std::fs::write(dir.path().join(LEASE), Uuid::now_v7().to_string()).unwrap();
        assert!(matches!(held.check(dir.path()), Standing::Lost(_)));
        std::fs::write(dir.path().join(LEASE), b"").unwrap();
        assert!(matches!(held.check(dir.path()), Standing::Lost(_)));
    }

    #[test]
    fn a_lease_removed_is_made_again_on_a_local_file_system_and_lost_on_a_share() {
        let dir = tempfile::tempdir().unwrap();
        let held = taken(dir.path());
        let lease = std::fs::read(dir.path().join(LEASE)).unwrap();
        std::fs::remove_file(dir.path().join(LEASE)).unwrap();
        assert_eq!(held.check(dir.path()), Standing::Kept);
        assert_eq!(std::fs::read(dir.path().join(LEASE)).unwrap(), lease);
        assert!(held.note().is_some_and(|note| note.contains("lease file")));

        let other = tempfile::tempdir().unwrap();
        let shared = on_a_network_share(|| taken(other.path()));
        std::fs::remove_file(other.path().join(LEASE)).unwrap();
        assert!(matches!(shared.check(other.path()), Standing::Lost(_)));
        assert!(!other.path().join(LEASE).exists());
    }

    #[test]
    fn a_lease_that_cannot_be_read_is_never_taken_as_kept() {
        let dir = tempfile::tempdir().unwrap();
        let held = taken(dir.path());
        std::fs::remove_file(dir.path().join(LEASE)).unwrap();
        std::fs::create_dir(dir.path().join(LEASE)).unwrap();
        match held.check(dir.path()) {
            Standing::Lost(why) => assert!(why.contains("could not be read"), "{why}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_folder_whose_lease_cannot_be_written_is_not_taken() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(LEASE).join("inside")).unwrap();
        let locked = lock_dir(open_dir(dir.path()).unwrap()).unwrap();
        match locked.with_file() {
            Err(Untaken::Refused(why)) => {
                assert!(why.contains("lease file could not be written"), "{why}");
            }
            other => panic!("{other:?}"),
        }

        // The witness: with nothing in its way, the same folder is taken, over a leftover name.
        std::fs::remove_dir_all(dir.path().join(LEASE)).unwrap();
        std::fs::write(dir.path().join(LEASE_NEW), b"left by a server that stopped").unwrap();
        let held = taken(dir.path());
        assert_eq!(held.check(dir.path()), Standing::Kept);
        assert!(!dir.path().join(LEASE_NEW).exists());
    }

    #[test]
    fn a_host_that_is_down_or_silent_reads_as_the_folder_unreachable() {
        for code in [
            Errno::HOSTDOWN,
            Errno::HOSTUNREACH,
            Errno::TIMEDOUT,
            Errno::STALE,
        ] {
            assert!(unreachable(Err(code)), "{code}");
        }
        for code in [Errno::EXIST, Errno::ACCESS] {
            assert!(!unreachable(Err(code)), "{code}");
        }
        assert!(!unreachable(Ok(())));
    }
}
