//! The disk store: one file per blob under `<folder>/<hex 0..4>/<hex>`, and a `tmp`
//! folder that holds bytes until they are whole. Every write and removal goes through the
//! folder's descriptor, which the store locked before it made or changed anything in it.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use rustix::fs::{AtFlags, Mode, OFlags};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::files::FolderFile;
use super::hash::Hash;
use super::threads::Threads;
use crate::failure::Failure;
use crate::folder_lock::{self, DirLocked, Held, Standing};
use crate::server_lock::Untaken;

pub const MARKER: &str = ".marfa-store";
pub const PENDING: &str = ".marfa-store.pending";
pub(super) const TMP: &str = "tmp";

// A copy that keeps its modification time still moves the time of the file's last change.
#[derive(Debug, PartialEq, Eq)]
pub struct Look {
    pub size: u64,
    modified: (i128, i128),
    changed: (i128, i128),
}

#[derive(Debug)]
pub struct Disk {
    id: String,
    root: PathBuf,
    place: Place,
    held: Mutex<Option<Arc<Area>>>,
    returning: Returning,
    threads: Threads,
}

#[derive(Debug)]
pub struct Area {
    folder: Arc<Held>,
    id: String,
    root: PathBuf,
    /// The folder's device and inode when its lock was taken, so that it can be told from
    /// another folder without a look at the descriptor held, which a disk that went away may
    /// not answer.
    identity: Option<(u64, u64)>,
    /// Set when the folder was found removed or its disk gone, and never cleared: the lock
    /// then covers a folder that may no longer be the one at its path, so nothing is written
    /// under it and it is never lent again.
    gone: AtomicBool,
    tmp: Mutex<Option<Arc<File>>>,
    unfit: Mutex<Option<String>>,
}

fn identity(dir: &File) -> Option<(u64, u64)> {
    let found = rustix::fs::fstat(dir).ok()?;
    Some((found.st_dev as u64, found.st_ino as u64))
}

impl Area {
    fn new(folder: Arc<Held>, private: bool, id: &str, root: &Path) -> Area {
        let identity = identity(folder.dir());
        Area {
            folder,
            id: id.to_string(),
            root: root.to_path_buf(),
            identity,
            gone: AtomicBool::new(false),
            tmp: Mutex::new(None),
            unfit: Mutex::new((!private).then(String::new)),
        }
    }

    fn dir(&self) -> &File {
        self.folder.dir()
    }

    fn is_at(&self, dir: &File) -> bool {
        self.identity.is_some() && self.identity == identity(dir)
    }

    fn is_gone(&self) -> bool {
        self.gone.load(Ordering::Acquire)
    }

    fn standing(&self, root: &Path) -> Standing {
        if self.is_gone() {
            return Standing::Moved { gone: true };
        }
        let found = self.folder.check(root);
        if found == (Standing::Moved { gone: true }) {
            self.gone.store(true, Ordering::Release);
        }
        found
    }

    /// Refused unless the folder at `root` is still the one the lock was taken on, by device and inode, holds this store's marker and holds no other server's lease.
    /// It does not show that a network share still honors the lock. It blocks.
    pub fn kept(&self, root: &Path) -> io::Result<()> {
        match self.standing(root) {
            Standing::Kept => self.marked(root),
            Standing::Moved { gone: false } => Err(io::Error::other(moved(root))),
            Standing::Moved { gone: true } => Err(io::Error::other(format!(
                "the folder at {} went away while the server held it, so the backup writes \
                 nothing more there",
                root.display()
            ))),
            Standing::Lost(why) => Err(io::Error::other(lost(root, &why))),
        }
    }

    fn marked(&self, root: &Path) -> io::Result<()> {
        match read_in(self.dir(), MARKER)? {
            Some(found) if found.trim() == self.id => Ok(()),
            _ => Err(io::Error::other(format!(
                "the folder at {} does not hold this store's marker, so nothing is written there",
                root.display()
            ))),
        }
    }

    /// `tmp`, made where a disk that came back, or a tool that copied it, left it out.
    fn tmp(&self) -> io::Result<Arc<File>> {
        let mut cached = self.tmp.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(tmp) = cached.as_ref()
            && let (Ok(open), Ok(named)) = (
                rustix::fs::fstat(&**tmp),
                rustix::fs::statat(self.dir(), TMP, AtFlags::SYMLINK_NOFOLLOW),
            )
            && (open.st_dev, open.st_ino) == (named.st_dev, named.st_ino)
        {
            return Ok(tmp.clone());
        }
        let (tmp, made) = open_or_make(self.dir(), TMP)?;
        if made {
            self.dir().sync_all()?;
        }
        let tmp = Arc::new(tmp);
        *cached = Some(tmp.clone());
        Ok(tmp)
    }

    /// Makes a returned blob folder private through the descriptor it was locked by. Until
    /// that succeeds, the folder takes no write.
    fn fit(&self, root: &Path) -> io::Result<()> {
        let mut unfit = self.unfit.lock().unwrap_or_else(PoisonError::into_inner);
        if unfit.is_none() {
            return Ok(());
        }
        #[cfg(test)]
        BETWEEN_LOCK_AND_MODE.with_borrow_mut(|between| between.take().map(|run| run()));
        match crate::private_files::secure_returned_blob_folder(self.dir(), root) {
            Ok(()) => {
                *unfit = None;
                Ok(())
            }
            Err(failure) => {
                if unfit.as_deref() != Some(failure.message.as_str()) {
                    tracing::warn!(reason = %failure.message, "A returned blob folder could not be made private");
                    *unfit = Some(failure.message.clone());
                }
                Err(io::Error::other(format!(
                    "the blob folder could not be made private, so no file can be stored: {}",
                    failure.message
                )))
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    static BETWEEN_LOCK_AND_MODE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        std::cell::RefCell::new(None);
}

#[cfg(test)]
fn between_lock_and_mode(run: impl FnOnce() + 'static) {
    BETWEEN_LOCK_AND_MODE.set(Some(Box::new(run)));
}

/// The files areas whose store was let go for a change of settings while work under way still held their lock. A store opened on the same folder shares the lock of a healthy one, and waits for the work that holds a gone one.
#[derive(Debug, Default)]
pub struct Lent(Mutex<Vec<Weak<Area>>>);

impl Lent {
    pub(super) fn keep(&self, areas: impl IntoIterator<Item = Weak<Area>>) {
        let mut lent = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        lent.retain(|held| held.strong_count() > 0);
        for area in areas {
            if area.strong_count() > 0 && !lent.iter().any(|held| held.ptr_eq(&area)) {
                lent.push(area);
            }
        }
    }

    fn alive(&self) -> Vec<Arc<Area>> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter_map(Weak::upgrade)
            .collect()
    }

    fn at(&self, root: &Path) -> Vec<Weak<Area>> {
        self.alive()
            .iter()
            .filter(|area| area.root == root)
            .map(Arc::downgrade)
            .collect()
    }
}

#[derive(Debug, Default)]
struct Returning {
    awaited: AtomicBool,
    refused: AtomicBool,
    let_go: AtomicBool,
    gone: Mutex<Vec<Weak<Area>>>,
    /// Kept apart from `Disk::held`, which the runtime waits on, since taking a lock does I/O.
    taking: Mutex<()>,
}

impl Returning {
    fn note(&self, area: &Arc<Area>) {
        let mut gone = self.gone.lock().unwrap_or_else(PoisonError::into_inner);
        gone.retain(|held| held.strong_count() > 0);
        let weak = Arc::downgrade(area);
        if !gone.iter().any(|held| held.ptr_eq(&weak)) {
            gone.push(weak);
        }
    }

    fn held(&self) -> Vec<Weak<Area>> {
        let mut gone = self.gone.lock().unwrap_or_else(PoisonError::into_inner);
        gone.retain(|held| held.strong_count() > 0);
        gone.clone()
    }
}

#[derive(Debug)]
pub struct Unwritable {
    pub waits: bool,
    pub why: String,
}

#[derive(Debug)]
struct Waits(String);

impl std::fmt::Display for Waits {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(&self.0)
    }
}

impl std::error::Error for Waits {}

pub fn waits(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|inner| inner.is::<Waits>())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Blobs,
    BackupFiles,
}

impl Place {
    fn named(self, root: &Path) -> String {
        match self {
            Place::Blobs => format!("The blob folder {}", root.display()),
            Place::BackupFiles => {
                format!("The backup folder's files area {}", root.display())
            }
        }
    }
}

fn refused(place: Place, root: &Path, what: &str, error: io::Error) -> Failure {
    Failure::start(format!("{} {what}: {error}", place.named(root)))
}

fn untaken(place: Place, root: &Path, untaken: Untaken) -> Failure {
    let named = place.named(root);
    Failure::start(match untaken {
        Untaken::Held => match place {
            Place::Blobs => format!(
                "{named} is open in another Marfa server. Stop that server, or give this one a \
                 blob folder of its own."
            ),
            Place::BackupFiles => format!(
                "{named} is open in another Marfa server, which runs a copy of this instance. \
                 Stop that server, or give this one a backup folder of its own."
            ),
        },
        Untaken::Unsupported(error) => {
            format!("{named} could not be locked: its file system takes no locks ({error})")
        }
        // The lock file of a server running as another account is refused here too.
        Untaken::Refused(why) => format!("{named} could not be locked: {why}"),
    })
}

fn moved(root: &Path) -> String {
    format!(
        "the folder at {} is not the one the server took, so nothing is written until that \
         folder is back",
        root.display()
    )
}

fn lost(root: &Path, why: &str) -> String {
    format!(
        "the server no longer has sole use of {}: {why}",
        root.display()
    )
}

#[derive(Debug)]
pub enum Taken {
    Dir(DirLocked),
    Whole(Held),
}

pub fn take_blob_folder(dir: File, root: &Path) -> Result<Taken, Failure> {
    let locked = folder_lock::lock_dir(dir).map_err(|(why, _)| untaken(Place::Blobs, root, why))?;
    let marked = matches!(marker_in(locked.dir(), root, Place::Blobs), Ok(Some(_)));
    if !marked {
        return Ok(Taken::Dir(locked));
    }
    locked
        .with_file()
        .map(Taken::Whole)
        .map_err(|why| untaken(Place::Blobs, root, why))
}

/// Takes the blob folder's locks, which the server does not start without.
pub fn lock_blobs(root: &Path) -> Result<Held, Failure> {
    let dir = folder_lock::open_dir(root)
        .map_err(|error| refused(Place::Blobs, root, "could not be opened", error))?;
    folder_lock::lock_dir(dir)
        .map_err(|(why, _)| why)
        .and_then(DirLocked::with_file)
        .map_err(|why| untaken(Place::Blobs, root, why))
}

/// Locks the folder at `root`; only the backup folder, which the server can start without, is
/// left unlocked where its file system takes no locks.
fn take(root: &Path, place: Place) -> Result<Held, Failure> {
    let dir = folder_lock::open_dir(root)
        .map_err(|error| refused(place, root, "could not be opened", error))?;
    match (folder_lock::lock_dir(dir), place) {
        (Ok(locked), _) => locked.with_file().map_err(|why| untaken(place, root, why)),
        (Err((Untaken::Unsupported(error), dir)), Place::BackupFiles) => {
            let why = format!("its file system takes no locks ({error})");
            tracing::warn!(
                folder = %root.display(),
                reason = %why,
                "The backup folder's files area is not locked, so another server could use it too"
            );
            Ok(Held::unlocked(dir, why))
        }
        (Err((why, _)), _) => Err(untaken(place, root, why)),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Found {
    Marked,
    Unmarked,
    Missing,
}

#[derive(Debug)]
pub struct Claim {
    area: Arc<Area>,
    id: String,
    root: PathBuf,
}

impl Claim {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn unlocked(&self) -> Option<&str> {
        self.area.folder.unlocked_why()
    }

    pub fn held(&self) -> bool {
        folder_lock::open_dir(&self.root).is_ok_and(|dir| self.area.is_at(&dir))
    }

    /// Removes the pending marker only where it still holds this claim; one already gone, or now another's, is left.
    pub fn undo(&self) -> io::Result<()> {
        if read_in(self.area.dir(), PENDING)?.is_none_or(|found| found.trim() != self.id) {
            return Ok(());
        }
        match rustix::fs::unlinkat(self.area.dir(), PENDING, AtFlags::empty()) {
            Ok(()) | Err(rustix::io::Errno::NOENT) => {}
            Err(error) => return Err(error.into()),
        }
        self.area.dir().sync_all()
    }

    pub fn waits(&self) -> bool {
        let dir = self.area.dir();
        [PENDING, MARKER].into_iter().any(|name| {
            read_in(dir, name).is_ok_and(|found| found.is_some_and(|found| found.trim() == self.id))
        })
    }

    /// Makes the pending marker the folder's marker, and answers the store it now holds. A
    /// marker already holding this claim's store, where a rename landed and the sync after it
    /// failed, is taken as made. It blocks.
    pub fn promote(&self) -> io::Result<Disk> {
        let dir = self.area.dir();
        match read_in(dir, PENDING)? {
            Some(found) if found.trim() == self.id => {
                rustix::fs::renameat(dir, PENDING, dir, MARKER)?;
            }
            _ if read_in(dir, MARKER)?.is_some_and(|found| found.trim() == self.id) => {}
            _ => {
                return Err(io::Error::other(
                    "its pending marker changed or went away before it was made the marker",
                ));
            }
        }
        dir.sync_all()?;
        Ok(Disk {
            id: self.id.clone(),
            root: self.root.clone(),
            place: Place::BackupFiles,
            held: Mutex::new(Some(self.area.clone())),
            returning: Returning::default(),
            threads: Threads::of(Place::BackupFiles),
        })
    }
}

enum Holding {
    Own(Arc<Area>),
    Locked(Held),
}

impl Holding {
    fn dir(&self) -> &File {
        match self {
            Holding::Own(area) => area.dir(),
            Holding::Locked(folder) => folder.dir(),
        }
    }

    fn into_area(self, id: &str, root: &Path) -> Arc<Area> {
        match self {
            // Work begun for another store keeps its own area, so that it is not taken for this
            // store's once the marker names it.
            Holding::Own(area) if area.id == id => area,
            Holding::Own(area) => Arc::new(Area::new(area.folder.clone(), true, id, root)),
            Holding::Locked(folder) => Arc::new(Area::new(Arc::new(folder), true, id, root)),
        }
    }
}

impl Disk {
    pub fn probe(root: &Path, place: Place) -> Result<Found, Failure> {
        if !root.is_dir() {
            return Ok(Found::Missing);
        }
        match read_marker(root, place)? {
            Some(_) => Ok(Found::Marked),
            None => Ok(Found::Unmarked),
        }
    }

    /// Reads the store's id from its marker, writing one for a folder that has none, and
    /// empties `tmp`, holding the folder's locks first unless `taken` holds them. A folder
    /// that takes no locks keeps its `tmp`, which another server may be writing. It blocks, so
    /// it runs before the server takes requests.
    pub fn open(root: &Path, place: Place, taken: Option<Taken>) -> Result<Disk, Failure> {
        let folder = match taken {
            Some(Taken::Whole(held)) => held,
            Some(Taken::Dir(locked)) => locked
                .with_file()
                .map_err(|why| untaken(place, root, why))?,
            None => {
                // The one thing made before the lock: a folder that is not there has no
                // server in it.
                if fs::symlink_metadata(root).is_err() {
                    fs::create_dir_all(root)
                        .map_err(|error| refused(place, root, "could not be made", error))?;
                }
                take(root, place)?
            }
        };
        let dir = folder.dir();
        let id = match marker_in(dir, root, place)? {
            Some(id) => id,
            None => {
                let id = Uuid::now_v7().to_string();
                write_in(dir, MARKER, &id)
                    .map_err(|error| refused(place, root, "got no marker", error))?;
                id
            }
        };
        let locked = folder.unlocked_why().is_none();
        if locked {
            empty_tmp(dir).map_err(|error| {
                refused(place, root, "has a tmp folder that did not empty", error)
            })?;
        }
        let area = Area::new(Arc::new(folder), true, &id, root);
        area.tmp()
            .map_err(|error| refused(place, root, "has no tmp folder", error))?;
        Ok(Disk {
            id,
            root: root.to_path_buf(),
            place,
            held: Mutex::new(Some(Arc::new(area))),
            returning: Returning::default(),
            threads: Threads::of(place),
        })
    }

    /// Shares the lock work under way still holds on the folder at `root` since its store was let go; one found gone is not shared, and the store waits for the work that holds it.
    /// A lent folder that is another folder now, or lost its lock file, gives nothing. Nothing is changed: that work may be writing in `tmp`. It blocks.
    pub fn shared_from(root: &Path, lent: &Lent) -> Option<Disk> {
        let dir = folder_lock::open_dir(root).ok()?;
        let id = marker_in(&dir, root, Place::BackupFiles).ok()??;
        let held = lent.alive();
        let at: Vec<&Arc<Area>> = held.iter().filter(|area| area.is_at(&dir)).collect();
        let Some(area) = at.iter().find(|area| area.id == id).or(at.first()).copied() else {
            // A disk that came back can have another device number.
            return held
                .iter()
                .any(|area| area.is_gone() && area.root == root && area.id == id)
                .then(|| Disk::unmounted_beside(id, root.to_path_buf(), Place::BackupFiles, lent));
        };
        match area.standing(root) {
            Standing::Kept if area.id == id => Some(Disk {
                id,
                root: root.to_path_buf(),
                place: Place::BackupFiles,
                held: Mutex::new(Some(area.clone())),
                returning: Returning::default(),
                threads: Threads::of(Place::BackupFiles),
            }),
            // The folder was adopted since the work that holds its lock began.
            Standing::Kept => {
                let disk = Disk {
                    held: Mutex::new(Some(Arc::new(Area::new(
                        area.folder.clone(),
                        true,
                        &id,
                        root,
                    )))),
                    id,
                    root: root.to_path_buf(),
                    place: Place::BackupFiles,
                    returning: Returning::default(),
                    threads: Threads::of(Place::BackupFiles),
                };
                disk.wait_for(lent.at(root));
                Some(disk)
            }
            Standing::Moved { gone: true } => {
                let disk = Disk::unmounted(id, root.to_path_buf(), Place::BackupFiles);
                disk.returning.note(area);
                Some(disk)
            }
            Standing::Moved { gone: false } | Standing::Lost(_) => None,
        }
    }

    pub fn unmounted(id: String, root: PathBuf, place: Place) -> Disk {
        let disk = Disk {
            id,
            root,
            place,
            held: Mutex::default(),
            returning: Returning::default(),
            threads: Threads::of(place),
        };
        disk.returning.awaited.store(true, Ordering::Release);
        disk
    }

    pub fn unmounted_beside(id: String, root: PathBuf, place: Place, lent: &Lent) -> Disk {
        let disk = Disk::unmounted(id, root, place);
        disk.wait_for(lent.at(&disk.root));
        disk
    }

    pub fn locks(&self) -> Vec<Weak<Area>> {
        let mut locks = self.returning.held();
        locks.extend(self.area().as_ref().map(Arc::downgrade));
        locks
    }

    pub fn wait_for(&self, areas: Vec<Weak<Area>>) {
        let mut gone = self
            .returning
            .gone
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for area in areas {
            if area.strong_count() > 0 && !gone.iter().any(|held| held.ptr_eq(&area)) {
                gone.push(area);
            }
        }
    }

    pub fn marked(root: &Path) -> Result<Option<String>, Failure> {
        read_marker(root, Place::BackupFiles)
    }

    fn area(&self) -> Option<Arc<Area>> {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The store's own lock is looked at first, since a disk that replaced the one it was taken on can have the same device and inode. It blocks.
    fn hold_at(&self, root: &Path) -> io::Result<Holding> {
        if let Some(area) = self.area()
            && area.standing(root) == (Standing::Moved { gone: true })
        {
            self.gone(&area);
        }
        let dir = folder_lock::open_dir(root)?;
        if let Some(area) = self.area()
            && area.is_at(&dir)
        {
            return Ok(Holding::Own(area));
        }
        let folder = match folder_lock::lock_dir(dir) {
            Ok(locked) => locked.with_file(),
            Err((Untaken::Unsupported(error), dir)) => Ok(Held::unlocked(
                dir,
                format!("its file system takes no locks ({error})"),
            )),
            Err((Untaken::Held, dir))
                if self
                    .returning
                    .held()
                    .iter()
                    .filter_map(Weak::upgrade)
                    .any(|area| area.is_at(&dir)) =>
            {
                return Err(self.waiting());
            }
            Err((why, _)) => Err(why),
        }
        .map_err(|why| io::Error::other(untaken(Place::BackupFiles, root, why).message))?;
        Ok(Holding::Locked(folder))
    }

    /// Claims the files area `root` for the store `id`, under its locks. An area that takes no locks must hold no other claim either.
    /// The id waits as a pending marker until [`Claim::promote`]. It blocks.
    pub fn claim(&self, root: &Path, id: &str) -> io::Result<Claim> {
        let area = self.hold_at(root)?.into_area(id, root);
        match read_in(area.dir(), MARKER)? {
            Some(found) if !found.trim().is_empty() && found.trim() != id => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("it holds the marker of another store, {}", found.trim()),
                ));
            }
            _ => {}
        }
        if area.folder.unlocked_why().is_some()
            && let Some(found) = read_in(area.dir(), PENDING)?
            && !found.trim().is_empty()
        {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!(
                    "it holds the claim of another adopt, for the store {}, which may be another \
                     server's, since its file system takes no locks. Stop any other Marfa server \
                     that uses the folder, then remove {}",
                    found.trim(),
                    root.join(PENDING).display()
                ),
            ));
        }
        area.tmp()?;
        if let Err(error) = write_in(area.dir(), PENDING, id) {
            // A full disk can leave the pending marker empty or half written.
            let _ = rustix::fs::unlinkat(area.dir(), PENDING, AtFlags::empty());
            return Err(error);
        }
        Ok(Claim {
            area,
            id: id.to_string(),
            root: root.to_path_buf(),
        })
    }

    pub fn claimed_unlocked(root: &Path) -> io::Result<Option<String>> {
        let dir = match folder_lock::open_dir(root) {
            Ok(dir) => dir,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let Some(found) = read_in(&dir, PENDING)?.filter(|found| !found.trim().is_empty()) else {
            return Ok(None);
        };
        match folder_lock::lock_dir(dir) {
            Err((Untaken::Unsupported(_), _)) => Ok(Some(found.trim().to_string())),
            _ => Ok(None),
        }
    }

    /// A files area that is not there fails as not found, since a claim in it is unread.
    pub fn pending(&self, root: &Path) -> io::Result<Option<Claim>> {
        if !root.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "the backup folder's files area is not there",
            ));
        }
        let holding = self.hold_at(root)?;
        if read_in(holding.dir(), MARKER)?.is_some_and(|found| !found.trim().is_empty()) {
            return Ok(None);
        }
        let Some(id) = read_in(holding.dir(), PENDING)?.filter(|id| !id.trim().is_empty()) else {
            return Ok(None);
        };
        let id = id.trim().to_string();
        if Uuid::parse_str(&id).is_err() {
            return Err(io::Error::other(format!(
                "its pending marker {} does not hold a store id",
                root.join(PENDING).display()
            )));
        }
        Ok(Some(Claim {
            area: holding.into_area(&id, root),
            id,
            root: root.to_path_buf(),
        }))
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn threads(&self) -> &Threads {
        &self.threads
    }

    pub fn file(&self, file: File) -> FolderFile {
        FolderFile::new(file, self.threads.clone())
    }

    pub fn let_go(&self) -> Vec<Weak<Area>> {
        self.returning.let_go.store(true, Ordering::Release);
        self.returning.awaited.store(false, Ordering::Release);
        let held = self
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let mut locks = self.returning.held();
        locks.extend(held.as_ref().map(Arc::downgrade));
        locks
    }

    /// The folder's lock, kept while the answer is, even once the store lets the folder go.
    pub fn hold(&self) -> io::Result<Arc<Area>> {
        self.writable()
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn unlocked(&self) -> Option<String> {
        self.area()
            .and_then(|area| area.folder.unlocked_why().map(str::to_string))
    }

    pub fn shared(&self) -> Option<String> {
        self.area()
            .and_then(|area| area.folder.shared().map(str::to_string))
    }

    pub fn lock_note(&self) -> Option<String> {
        self.area().and_then(|area| area.folder.note())
    }

    pub fn with_dir<T>(&self, run: impl FnOnce(&File) -> T) -> Option<T> {
        self.area().map(|area| run(area.dir()))
    }

    fn path_of(&self, hash: &Hash) -> PathBuf {
        file_of(&self.root, hash)
    }

    /// The folder is there and still holds this store's marker. A folder that went away, a
    /// drive that did not mount and an empty mount point all fail this.
    pub fn reachable(&self) -> bool {
        fs::read_to_string(self.root.join(MARKER)).is_ok_and(|text| text.trim() == self.id)
    }

    pub fn reached(&self) -> bool {
        self.reach().is_ok()
    }

    /// The failure is of kind `ResourceBusy` where another server holds the folder's lock, or earlier work of this server does.
    pub fn reach(&self) -> Result<(), Option<io::Error>> {
        if self.reachable() {
            return Ok(());
        }
        let claimed = self.place == Place::BackupFiles
            && fs::read_to_string(self.root.join(PENDING)).is_ok_and(|id| id.trim() == self.id);
        if !claimed {
            return Err(None);
        }
        self.writable().map_err(Some)?;
        if self.reachable() { Ok(()) } else { Err(None) }
    }

    fn unreachable() -> io::Error {
        io::Error::other("the disk store's folder or marker is missing")
    }

    pub fn unwritable(&self) -> Option<Unwritable> {
        self.writable().err().map(|error| Unwritable {
            waits: waits(&error),
            why: error.to_string(),
        })
    }

    /// A folder that returned after the start, or after the one held was removed or its disk went away, is taken back here.
    fn writable(&self) -> io::Result<Arc<Area>> {
        if self.returning.let_go.load(Ordering::Acquire) {
            return Err(io::Error::other("the store has let its folder go"));
        }
        let mut retaken = false;
        let area = loop {
            let area = match self.area() {
                Some(area) => area,
                None => self.take_back()?,
            };
            if self.place == Place::Blobs {
                area.fit(&self.root)?;
            }
            // Checked after the folder is taken and made private, either of which a folder
            // put at the path meanwhile would otherwise pass.
            match area.standing(&self.root) {
                Standing::Kept => break area,
                Standing::Moved { gone: false } => {
                    return Err(self.refusing(moved(&self.root)));
                }
                Standing::Lost(why) => return Err(self.refusing(lost(&self.root, &why))),
                Standing::Moved { gone: true } => {
                    self.gone(&area);
                    if retaken {
                        return Err(Disk::unreachable());
                    }
                    retaken = true;
                }
            }
        };
        if marker_in(area.dir(), &self.root, self.place)
            .ok()
            .flatten()
            .as_deref()
            != Some(self.id.as_str())
        {
            return Err(Disk::unreachable());
        }
        self.returning.refused.store(false, Ordering::Release);
        Ok(area)
    }

    fn gone(&self, area: &Arc<Area>) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        if held.as_ref().is_some_and(|now| Arc::ptr_eq(now, area)) {
            held.take();
            self.returning.note(area);
            self.returning.awaited.store(true, Ordering::Release);
        }
    }

    fn waiting(&self) -> io::Error {
        let why = format!(
            "work that began in {} earlier has not ended, so the server waits for it \
             before it takes the folder again",
            self.root.display()
        );
        self.refused(io::Error::new(io::ErrorKind::ResourceBusy, Waits(why)))
    }

    fn refusing(&self, why: String) -> io::Error {
        self.refusing_as(io::ErrorKind::Other, why)
    }

    fn refusing_as(&self, kind: io::ErrorKind, why: String) -> io::Error {
        self.refused(io::Error::new(kind, why))
    }

    fn refused(&self, error: io::Error) -> io::Error {
        if !self.returning.refused.swap(true, Ordering::AcqRel) {
            tracing::warn!(reason = %error, "A disk store refuses writes");
        }
        error
    }

    /// Nothing is written in any folder without the marker.
    fn take_back(&self) -> io::Result<Arc<Area>> {
        let returning = &self.returning;
        let _one_at_a_time = returning
            .taking
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(area) = self.area() {
            return Ok(area);
        }
        if !returning.awaited.load(Ordering::Acquire) {
            return Err(Disk::unreachable());
        }
        // Before anything is opened: a folder that went away is not taken again, nor its old
        // lock looked at, while work that began in it holds that lock.
        if self.place == Place::BackupFiles && !returning.held().is_empty() {
            return Err(self.waiting());
        }
        let dir = match self.place {
            Place::Blobs => crate::private_files::open_returned_blob_folder(&self.root)
                .map_err(|failure| io::Error::other(failure.message))?,
            Place::BackupFiles => folder_lock::open_dir(&self.root)?,
        };
        let marked = |dir: &File| {
            marker_in(dir, &self.root, self.place)
                .ok()
                .flatten()
                .as_deref()
                == Some(self.id.as_str())
        };
        // An adopt recorded this store but ended before the folder took its marker.
        let claimed = |dir: &File| {
            self.place == Place::BackupFiles
                && read_in(dir, MARKER).is_ok_and(|found| found.is_none_or(|m| m.trim().is_empty()))
                && read_in(dir, PENDING)
                    .is_ok_and(|found| found.is_some_and(|id| id.trim() == self.id))
        };
        let promoting = !marked(&dir);
        if promoting && !claimed(&dir) {
            return Err(Disk::unreachable());
        }
        let folder = match folder_lock::lock_dir(dir) {
            Ok(locked) => locked.with_file(),
            Err((Untaken::Unsupported(error), dir)) if self.place == Place::BackupFiles => Ok(
                Held::unlocked(dir, format!("its file system takes no locks ({error})")),
            ),
            Err((why, _)) => Err(why),
        };
        let folder = folder.map_err(|why| {
            let kind = match why {
                Untaken::Held => io::ErrorKind::ResourceBusy,
                _ => io::ErrorKind::Other,
            };
            let failure = untaken(self.place, &self.root, why);
            self.refusing_as(
                kind,
                match self.place {
                    Place::Blobs => format!(
                        "the blob folder could not be locked, so no file can be stored: {}",
                        failure.message
                    ),
                    Place::BackupFiles => failure.message.trim_end_matches('.').to_string(),
                },
            )
        })?;
        if promoting {
            if !claimed(folder.dir()) {
                return Err(Disk::unreachable());
            }
            rustix::fs::renameat(folder.dir(), PENDING, folder.dir(), MARKER)?;
            folder.dir().sync_all()?;
            tracing::info!("The backup folder took the store an earlier adopt recorded");
        }
        let area = Arc::new(Area::new(
            Arc::new(folder),
            self.place == Place::BackupFiles,
            &self.id,
            &self.root,
        ));
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        // `let_go` may have run since the look above, and the folder then closes here.
        if !returning.awaited.swap(false, Ordering::AcqRel) {
            return Err(io::Error::other("the store has let its folder go"));
        }
        *held = Some(area.clone());
        Ok(area)
    }

    fn staging(&self) -> io::Result<(Arc<Area>, Arc<File>)> {
        let area = self.writable()?;
        let tmp = area.tmp()?;
        Ok((area, tmp))
    }

    pub fn stage(&self) -> io::Result<Staged> {
        let (area, tmp) = self.staging()?;
        let name = Uuid::now_v7().to_string();
        let file = create_in(&tmp, &name, OFlags::WRONLY)?;
        Ok(Staged {
            area,
            tmp,
            name,
            file: Some(file),
            hasher: Sha256::new(),
            size: 0,
            published: false,
            threads: self.threads.clone(),
        })
    }

    pub fn scratch(&self) -> io::Result<Scratch> {
        let (area, tmp) = self.staging()?;
        let name = Uuid::now_v7().to_string();
        let file = self.file(create_in(&tmp, &name, OFlags::RDWR)?);
        Ok(Scratch {
            _area: Some(area),
            tmp,
            name,
            file,
            threads: self.threads.clone(),
        })
    }

    /// Moves a sealed file into place over whatever stands there, which may be a damaged
    /// copy's bytes, and syncs every folder whose entries changed. Only a file staged in the
    /// folder the store writes in now is moved.
    pub fn publish(&self, staged: &mut Staged, hash: &Hash) -> io::Result<()> {
        let area = self.writable()?;
        if !Arc::ptr_eq(&area, &staged.area) {
            return Err(io::Error::other(
                "the file was staged in a folder the store no longer writes in",
            ));
        }
        let hex = hash.hex();
        let (shard, made) = open_or_make(area.dir(), &hex[0..4])?;
        rustix::fs::renameat(&*staged.tmp, staged.name.as_str(), &shard, hex)?;
        staged.published = true;
        shard.sync_all()?;
        if made {
            area.dir().sync_all()?;
        }
        Ok(())
    }

    pub fn open_blob(&self, hash: &Hash) -> io::Result<File> {
        if !self.reachable() {
            return Err(Disk::unreachable());
        }
        File::open(self.path_of(hash))
    }

    pub fn size_of(&self, hash: &Hash) -> io::Result<Option<u64>> {
        if !self.reachable() {
            return Err(Disk::unreachable());
        }
        match fs::metadata(self.path_of(hash)) {
            Ok(meta) => Ok(Some(meta.len())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    // The path can name another folder, or one whose drive went away, by the time a file in it is
    // opened. So what the record changes on is read through the folder the server took, and only
    // while that folder stands at the path before and after.
    fn judged<T>(&self, look: impl FnOnce(&File) -> io::Result<T>) -> io::Result<T> {
        let area = self.writable()?;
        let found = look(area.dir())?;
        if Arc::ptr_eq(&area, &self.writable()?) {
            Ok(found)
        } else {
            Err(Disk::unreachable())
        }
    }

    pub fn judged_size(&self, hash: &Hash) -> io::Result<Option<u64>> {
        Ok(self.judged_look(hash)?.map(|look| look.size))
    }

    pub fn judged_look(&self, hash: &Hash) -> io::Result<Option<Look>> {
        self.judged(
            |dir| match rustix::fs::statat(dir, file_in(hash), AtFlags::empty()) {
                Ok(found) => Ok(Some(Look {
                    size: found.st_size.try_into().map_err(io::Error::other)?,
                    modified: (i128::from(found.st_mtime), i128::from(found.st_mtime_nsec)),
                    changed: (i128::from(found.st_ctime), i128::from(found.st_ctime_nsec)),
                })),
                Err(rustix::io::Errno::NOENT) => Ok(None),
                Err(error) => Err(error.into()),
            },
        )
    }

    pub fn rehash(&self, hash: &Hash, changed: bool) -> io::Result<Option<(u64, Hash)>> {
        self.judged(|dir| hashed_in(dir, hash, changed))
    }

    /// Removes each file in `tmp` staged before `before`, which only a process that ended left.
    /// A folder that takes no locks keeps them: another server may be writing them. It blocks.
    pub fn clear_tmp_before(&self, before: std::time::SystemTime) -> io::Result<usize> {
        let area = self.writable()?;
        if area.folder.unlocked_why().is_some() {
            return Ok(0);
        }
        let tmp = match open_at(area.dir(), TMP, OFlags::DIRECTORY) {
            Ok(tmp) => tmp,
            Err(rustix::io::Errno::NOENT) => return Ok(0),
            Err(error) => return Err(error.into()),
        };
        let mut cleared = 0;
        for name in names_in(&tmp)? {
            let staged_at = Uuid::parse_str(&name)
                .ok()
                .and_then(|id| id.get_timestamp())
                .map(|stamp| {
                    let (seconds, nanos) = stamp.to_unix();
                    std::time::UNIX_EPOCH + std::time::Duration::new(seconds, nanos)
                });
            if staged_at.is_none_or(|at| at < before) {
                match rustix::fs::unlinkat(&tmp, name.as_str(), AtFlags::empty()) {
                    Ok(()) => cleared += 1,
                    Err(rustix::io::Errno::NOENT) => {}
                    Err(error) => return Err(error.into()),
                }
            }
        }
        if cleared > 0 {
            tmp.sync_all()?;
        }
        Ok(cleared)
    }

    pub fn spool(&self) -> io::Result<Vec<(String, u64)>> {
        let entries = match fs::read_dir(self.root.join(TMP)) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut files = Vec::new();
        for entry in entries {
            let entry = entry?;
            match entry.metadata() {
                Ok(meta) => {
                    files.push((entry.file_name().to_string_lossy().into_owned(), meta.len()))
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        files.sort();
        Ok(files)
    }

    pub fn delete(&self, hash: &Hash) -> io::Result<()> {
        let area = self.writable()?;
        let hex = hash.hex();
        let shard = match open_at(area.dir(), &hex[0..4], OFlags::DIRECTORY) {
            Ok(shard) => shard,
            Err(rustix::io::Errno::NOENT) => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        match rustix::fs::unlinkat(&shard, hex, AtFlags::empty()) {
            Ok(()) => shard.sync_all(),
            Err(rustix::io::Errno::NOENT) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }
}

fn file_in(hash: &Hash) -> PathBuf {
    let hex = hash.hex();
    Path::new(&hex[0..4]).join(hex)
}

pub fn file_of(root: &Path, hash: &Hash) -> PathBuf {
    root.join(file_in(hash))
}

fn hashed_in(dir: &File, hash: &Hash, changed: bool) -> io::Result<Option<(u64, Hash)>> {
    let flags = OFlags::RDONLY | OFlags::CLOEXEC;
    let mut file = match rustix::fs::openat(dir, file_in(hash), flags, Mode::empty()) {
        Ok(file) => File::from(file),
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let (mut hasher, mut size, mut buffer) = (Sha256::new(), 0u64, vec![0; 256 * 1024]);
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        if changed && size == 0 {
            buffer[0] ^= 0xff;
        }
        hasher.update(&buffer[..count]);
        size += count as u64;
    }
    Ok(Some((size, Hash::from_digest(&hasher.finalize()))))
}

fn open_at(dir: impl AsFd, name: &str, flags: OFlags) -> rustix::io::Result<File> {
    rustix::fs::openat(
        dir,
        name,
        flags | OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map(File::from)
}

fn open_or_make(dir: &File, name: &str) -> io::Result<(File, bool)> {
    match open_at(dir, name, OFlags::DIRECTORY) {
        Ok(found) => return Ok((found, false)),
        Err(rustix::io::Errno::NOENT) => {}
        Err(error) => return Err(error.into()),
    }
    let made = match rustix::fs::mkdirat(dir, name, Mode::from_raw_mode(0o777)) {
        Ok(()) => true,
        Err(rustix::io::Errno::EXIST) => false,
        Err(error) => return Err(error.into()),
    };
    Ok((open_at(dir, name, OFlags::DIRECTORY)?, made))
}

fn create_in(dir: &File, name: &str, access: OFlags) -> io::Result<File> {
    Ok(rustix::fs::openat(
        dir,
        name,
        access | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_raw_mode(0o666),
    )
    .map(File::from)?)
}

/// The text of the file `name` in `dir`, or `None` where there is none. A FIFO there blocks the
/// read until it is written.
fn read_in(dir: &File, name: &str) -> io::Result<Option<String>> {
    let mut file = match open_at(dir, name, OFlags::empty()) {
        Ok(file) => file,
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    Ok(Some(text))
}

#[cfg(test)]
thread_local! {
    static ROOM: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn with_room<T>(bytes: usize, run: impl FnOnce() -> T) -> T {
    ROOM.set(Some(bytes));
    let ran = run();
    ROOM.set(None);
    ran
}

fn write_in(dir: &File, name: &str, text: &str) -> io::Result<()> {
    let mut file = File::from(rustix::fs::openat(
        dir,
        name,
        OFlags::WRONLY | OFlags::CREATE | OFlags::TRUNC | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_raw_mode(0o666),
    )?);
    #[cfg(test)]
    if let Some(room) = ROOM.get()
        && room < text.len()
    {
        file.write_all(&text.as_bytes()[..room])?;
        return Err(io::Error::from_raw_os_error(libc::ENOSPC));
    }
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    drop(file);
    dir.sync_all()
}

fn names_in(dir: &File) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in rustix::fs::Dir::read_from(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name != "." && name != ".." {
            names.push(name);
        }
    }
    Ok(names)
}

fn empty(dir: &File) -> io::Result<()> {
    for name in names_in(dir)? {
        match rustix::fs::unlinkat(dir, name.as_str(), AtFlags::empty()) {
            Ok(()) | Err(rustix::io::Errno::NOENT) => continue,
            Err(rustix::io::Errno::ISDIR | rustix::io::Errno::PERM) => {}
            Err(error) => return Err(error.into()),
        }
        let inner = open_at(dir, &name, OFlags::DIRECTORY)?;
        empty(&inner)?;
        match rustix::fs::unlinkat(dir, name.as_str(), AtFlags::REMOVEDIR) {
            Ok(()) | Err(rustix::io::Errno::NOENT) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn empty_tmp(dir: &File) -> io::Result<()> {
    let tmp = match open_at(dir, TMP, OFlags::DIRECTORY) {
        Ok(tmp) => tmp,
        Err(rustix::io::Errno::NOENT) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    empty(&tmp)?;
    tmp.sync_all()
}

fn parsed(text: &str, root: &Path) -> Result<Option<String>, Failure> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    Uuid::parse_str(text.trim())
        .map(|id| Some(id.to_string()))
        .map_err(|_| {
            Failure::start(format!(
                "The marker {} does not hold a store id.",
                root.join(MARKER).display()
            ))
        })
}

fn read_marker(root: &Path, place: Place) -> Result<Option<String>, Failure> {
    match fs::read_to_string(root.join(MARKER)) {
        Ok(text) => parsed(&text, root),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(refused(place, root, "has an unreadable marker", error)),
    }
}

fn marker_in(dir: &File, root: &Path, place: Place) -> Result<Option<String>, Failure> {
    match read_in(dir, MARKER) {
        Ok(Some(text)) => parsed(&text, root),
        Ok(None) => Ok(None),
        Err(error) => Err(refused(place, root, "has an unreadable marker", error)),
    }
}

#[derive(Debug)]
pub struct Staged {
    /// Held so the folder stays locked until the upload ends.
    area: Arc<Area>,
    tmp: Arc<File>,
    name: String,
    file: Option<File>,
    hasher: Sha256,
    size: u64,
    published: bool,
    threads: Threads,
}

impl Staged {
    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        let Some(file) = self.file.as_mut() else {
            return Err(io::Error::other("a staged file was closed"));
        };
        file.write_all(bytes)?;
        self.hasher.update(bytes);
        self.size += bytes.len() as u64;
        Ok(())
    }

    pub fn reopen(&self) -> io::Result<File> {
        Ok(open_at(&*self.tmp, &self.name, OFlags::empty())?)
    }

    pub fn seal(&mut self) -> io::Result<Hash> {
        let Some(file) = self.file.take() else {
            return Err(io::Error::other("a staged file was closed"));
        };
        file.sync_all()?;
        Ok(Hash::from_digest(&self.hasher.clone().finalize()))
    }

    pub fn unspool(&self) -> Unspool {
        Unspool {
            tmp: self.tmp.clone(),
            name: self.name.clone(),
        }
    }

    #[cfg(test)]
    fn exists(&self) -> bool {
        rustix::fs::statat(&*self.tmp, self.name.as_str(), AtFlags::SYMLINK_NOFOLLOW).is_ok()
    }

    // It blocks.
    pub fn discard(mut self) {
        self.published = true;
        self.unspool().run();
    }
}

#[derive(Debug)]
pub struct Unspool {
    tmp: Arc<File>,
    name: String,
}

impl Unspool {
    pub fn run(self) {
        let _ = rustix::fs::unlinkat(&*self.tmp, self.name.as_str(), AtFlags::empty());
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if !self.published {
            let (file, spooled) = (self.file.take(), self.unspool());
            self.threads.soon(move || {
                drop(file);
                spooled.run();
            });
        }
    }
}

#[derive(Debug)]
pub struct Scratch {
    _area: Option<Arc<Area>>,
    tmp: Arc<File>,
    name: String,
    file: FolderFile,
    threads: Threads,
}

impl Scratch {
    #[cfg(test)]
    pub fn at(path: PathBuf) -> io::Result<Scratch> {
        let threads = Threads::of(Place::Blobs);
        let folder = path.parent().unwrap_or(Path::new("."));
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .ok_or_else(|| io::Error::other("a scratch path has no name"))?;
        let tmp = Arc::new(folder_lock::open_dir(folder)?);
        let file = FolderFile::new(create_in(&tmp, &name, OFlags::RDWR)?, threads.clone());
        Ok(Scratch {
            _area: None,
            tmp,
            name,
            file,
            threads,
        })
    }

    pub fn file(&self) -> FolderFile {
        self.file.clone()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let spooled = Unspool {
            tmp: self.tmp.clone(),
            name: std::mem::take(&mut self.name),
        };
        self.threads.soon(move || spooled.run());
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::MetadataExt as _;

    use super::*;
    use crate::folder_lock::LOCK;
    use crate::server_lock::{without_locks, without_locks_answering};
    use tempfile::TempDir;

    const NO_LOCKS: [i32; 3] = [libc::ENOTSUP, libc::EOPNOTSUPP, libc::ENOLCK];

    fn gone_and_back_while_held() -> (TempDir, Disk, Arc<Area>) {
        let parent = TempDir::new().unwrap();
        let root = parent.path().join("files");
        let disk = Disk::open(&root, Place::BackupFiles, None).unwrap();
        let held = disk.hold().unwrap();
        let away = parent.path().join("away");
        fs::rename(&root, &away).unwrap();
        folder_lock::as_removed(|| assert!(disk.unwritable().is_some()));
        fs::rename(&away, &root).unwrap();
        (parent, disk, held)
    }

    #[test]
    fn a_folder_back_while_a_backup_begun_before_it_went_away_holds_its_lock_is_refused_until_that_ends()
     {
        let (parent, disk, held) = gone_and_back_while_held();
        let root = parent.path().join("files");

        let refused = disk.hold().unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::ResourceBusy, "{refused}");
        let said = refused.to_string();
        assert!(
            said.contains("work that began in")
                && said.ends_with("so the server waits for it before it takes the folder again")
                && !said.contains("another Marfa server"),
            "{said}"
        );
        assert!(disk.unwritable().is_some_and(|found| found.waits));
        // The witness: the folder is back and its lock is the only thing in the way.
        assert!(disk.reachable());
        assert!(Disk::open(&root, Place::BackupFiles, None).is_err());

        drop(held);
        let again = disk.hold().unwrap();
        assert!(again.kept(&root).is_ok());
    }

    #[test]
    fn a_folder_back_while_another_server_holds_it_is_refused_as_held_by_that_server() {
        let parent = TempDir::new().unwrap();
        let root = parent.path().join("files");
        let disk = Disk::open(&root, Place::BackupFiles, None).unwrap();
        drop(disk.hold().unwrap());
        let away = parent.path().join("away");
        fs::rename(&root, &away).unwrap();
        folder_lock::as_removed(|| assert!(disk.unwritable().is_some()));
        fs::rename(&away, &root).unwrap();
        let other = folder_lock::lock_dir(folder_lock::open_dir(&root).unwrap()).unwrap();

        let refused = disk.hold().unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::ResourceBusy, "{refused}");
        assert!(
            refused.to_string().contains("open in another Marfa server"),
            "{refused}"
        );
        assert!(disk.unwritable().is_some_and(|found| !found.waits));
        drop(other);
    }

    #[test]
    fn a_held_folder_that_went_away_stays_gone_and_one_replaced_is_another_folder() {
        let parent = TempDir::new().unwrap();
        let root = parent.path().join("files");
        let disk = Disk::open(&root, Place::BackupFiles, None).unwrap();
        let held = disk.hold().unwrap();
        fs::rename(&root, parent.path().join("away")).unwrap();
        fs::create_dir(&root).unwrap();
        let gone = folder_lock::as_removed(|| held.kept(&root).unwrap_err().to_string());
        assert!(
            gone.contains("went away while the server held it"),
            "{gone}"
        );
        // Found gone once, the lock is never looked at again, though the folder is back.
        let again = held.kept(&root).unwrap_err().to_string();
        assert!(
            again.contains("went away while the server held it"),
            "{again}"
        );

        let other = parent.path().join("other");
        let second = Disk::open(&other, Place::BackupFiles, None).unwrap();
        let lock = second.hold().unwrap();
        fs::rename(&other, parent.path().join("moved")).unwrap();
        fs::create_dir(&other).unwrap();
        let replaced = lock.kept(&other).unwrap_err().to_string();
        assert!(
            replaced.contains("is not the one the server took"),
            "{replaced}"
        );
    }

    #[test]
    fn a_folder_let_go_for_a_change_of_settings_is_shared_with_the_work_that_still_holds_it() {
        let parent = TempDir::new().unwrap();
        let root = parent.path().join("files");
        let disk = Disk::open(&root, Place::BackupFiles, None).unwrap();
        let held = disk.hold().unwrap();
        let lent = Lent::default();
        lent.keep(disk.let_go());
        // The witness: the folder refuses a second lock while that work holds it.
        assert!(Disk::open(&root, Place::BackupFiles, None).is_err());

        let shared = Disk::shared_from(&root, &lent).unwrap();
        assert!(Arc::ptr_eq(&held, &shared.hold().unwrap()));

        drop((shared, held));
        assert!(Disk::shared_from(&root, &lent).is_none());
        assert!(Disk::open(&root, Place::BackupFiles, None).is_ok());
    }

    #[test]
    fn a_folder_found_gone_is_never_lent_and_a_store_on_it_waits_for_the_work_that_holds_it() {
        let (parent, disk, held) = gone_and_back_while_held();
        let root = parent.path().join("files");
        let lent = Lent::default();
        lent.keep(disk.let_go());
        // The witness: the work still holds the lock that the folder, back at its path, refuses.
        assert!(Disk::open(&root, Place::BackupFiles, None).is_err());
        let waiting = Disk::shared_from(&root, &lent).unwrap();
        assert!(waiting.unwritable().is_some_and(|found| found.waits));
        assert!(waiting.with_dir(|_| ()).is_none());

        drop(held);
        assert!(waiting.hold().is_ok());
    }

    #[test]
    fn a_folder_named_again_while_away_waits_for_the_work_that_held_it_when_it_is_back() {
        let parent = TempDir::new().unwrap();
        let root = parent.path().join("files");
        let disk = Disk::open(&root, Place::BackupFiles, None).unwrap();
        let held = disk.hold().unwrap();
        let (id, lent) = (disk.id().to_string(), Lent::default());
        lent.keep(disk.let_go());
        let away = parent.path().join("away");
        fs::rename(&root, &away).unwrap();

        let named = Disk::unmounted_beside(id, root.clone(), Place::BackupFiles, &lent);
        fs::rename(&away, &root).unwrap();
        let said = named.hold().unwrap_err();
        assert_eq!(said.kind(), io::ErrorKind::ResourceBusy, "{said}");
        assert!(named.unwritable().is_some_and(|found| found.waits));
        // The witness: a store not told of the work blames another server.
        let alone = Disk::unmounted(named.id().to_string(), root.clone(), Place::BackupFiles);
        assert!(alone.unwritable().is_some_and(|found| !found.waits));

        drop(held);
        assert!(named.hold().is_ok());
    }

    #[test]
    fn a_lent_folder_is_looked_at_only_where_it_matches_the_folder_named() {
        let parent = TempDir::new().unwrap();
        let (first, second) = (parent.path().join("first"), parent.path().join("second"));
        let disk = Disk::open(&first, Place::BackupFiles, None).unwrap();
        let held = disk.hold().unwrap();
        let lent = Lent::default();
        lent.keep(disk.let_go());
        let other = Disk::open(&second, Place::BackupFiles, None).unwrap();
        // A folder the lock was not taken on matches nothing, whatever the lock's state, and the
        // lock of another folder is not looked at: a look would find it gone.
        folder_lock::as_removed(|| assert!(Disk::shared_from(&second, &lent).is_none()));
        assert!(!held.is_gone());
        let shared = Disk::shared_from(&first, &lent).unwrap();
        assert!(Arc::ptr_eq(&held, &shared.hold().unwrap()));
        drop((held, other));
    }

    #[test]
    fn a_lent_folder_whose_marker_names_another_store_is_shared_over_the_same_lock_for_that_store()
    {
        let parent = TempDir::new().unwrap();
        let root = parent.path().join("files");
        let disk = Disk::open(&root, Place::BackupFiles, None).unwrap();
        let held = disk.hold().unwrap();
        let lent = Lent::default();
        lent.keep(disk.let_go());
        // The witness: the same folder is shared while its marker names the store.
        assert!(Disk::shared_from(&root, &lent).is_some());

        let other = Uuid::now_v7().to_string();
        fs::write(root.join(MARKER), &other).unwrap();
        let shared = Disk::shared_from(&root, &lent).unwrap();
        assert_eq!(shared.id(), other);
        assert!(Arc::ptr_eq(&shared.hold().unwrap().folder, &held.folder));
        assert!(held.kept(&root).is_err());
        drop(held);
    }

    fn gone_and_replaced_by_a_copy(parent: &Path, disk: &Disk, root: &Path) -> PathBuf {
        let away = parent.join("away");
        fs::rename(root, &away).unwrap();
        folder_lock::as_removed(|| assert!(disk.unwritable().is_some()));
        fs::create_dir(root).unwrap();
        fs::copy(away.join(MARKER), root.join(MARKER)).unwrap();
        fs::create_dir(root.join(TMP)).unwrap();
        fs::write(root.join(TMP).join("half"), b"x").unwrap();
        away
    }

    #[test]
    fn a_folder_named_again_that_is_another_folder_than_the_one_found_gone_waits_for_that_work() {
        let parent = TempDir::new().unwrap();
        let root = parent.path().join("files");
        let disk = Disk::open(&root, Place::BackupFiles, None).unwrap();
        let held = disk.hold().unwrap();
        gone_and_replaced_by_a_copy(parent.path(), &disk, &root);
        let lent = Lent::default();
        lent.keep(disk.let_go());

        let named = Disk::shared_from(&root, &lent).unwrap();
        assert!(named.unwritable().is_some_and(|found| found.waits));
        assert!(root.join(TMP).join("half").exists(), "tmp was emptied");
        // The witness: a store opened on the folder takes it at once and empties its tmp.
        let opened = Disk::open(&root, Place::BackupFiles, None).unwrap();
        assert!(!root.join(TMP).join("half").exists());
        drop(opened);

        drop(held);
        assert!(named.hold().is_ok());
    }

    #[test]
    fn a_folder_named_again_that_holds_another_stores_marker_is_not_taken_for_the_one_found_gone() {
        let parent = TempDir::new().unwrap();
        let root = parent.path().join("files");
        let disk = Disk::open(&root, Place::BackupFiles, None).unwrap();
        let held = disk.hold().unwrap();
        gone_and_replaced_by_a_copy(parent.path(), &disk, &root);
        let lent = Lent::default();
        lent.keep(disk.let_go());
        // The witness: with its own marker the folder is taken for that store.
        assert!(Disk::shared_from(&root, &lent).is_some());

        fs::write(root.join(MARKER), Uuid::now_v7().to_string()).unwrap();
        assert!(Disk::shared_from(&root, &lent).is_none());
        drop(held);
    }

    #[test]
    fn a_claim_of_a_folder_the_store_holds_is_for_the_new_store_and_not_for_work_begun_before() {
        let parent = TempDir::new().unwrap();
        let root = parent.path().join("files");
        let disk = Disk::open(&root, Place::BackupFiles, None).unwrap();
        let before = disk.hold().unwrap();
        fs::remove_file(root.join(MARKER)).unwrap();
        let id = Uuid::now_v7().to_string();

        let claim = disk.claim(&root, &id).unwrap();
        assert!(
            Arc::ptr_eq(&claim.area.folder, &before.folder),
            "a second lock was taken"
        );
        let adopted = claim.promote().unwrap();
        let after = adopted.hold().unwrap();
        assert!(after.kept(&root).is_ok());
        let said = before.kept(&root).unwrap_err().to_string();
        assert!(said.contains("does not hold this store's marker"), "{said}");
    }

    #[test]
    fn an_adopt_of_another_unmarked_folder_does_not_wait_for_work_begun_in_the_one_gone() {
        let parent = TempDir::new().unwrap();
        let root = parent.path().join("files");
        let disk = Disk::open(&root, Place::BackupFiles, None).unwrap();
        let before = disk.hold().unwrap();
        fs::rename(&root, parent.path().join("away")).unwrap();
        fs::create_dir(&root).unwrap();
        folder_lock::as_removed(|| assert!(disk.unwritable().is_some()));
        // The witness: the work that began in the folder gone still holds its lock.
        assert!(!disk.locks().is_empty());

        let id = Uuid::now_v7().to_string();
        let claim = disk.claim(&root, &id).unwrap();
        claim.undo().unwrap();
        // That work checks the marker of its own store, so it writes nothing there.
        assert!(before.kept(&root).is_err());
    }

    #[test]
    fn an_adopt_of_the_folder_work_found_gone_still_holds_waits_and_does_not_blame_another_server()
    {
        let (parent, disk, held) = gone_and_back_while_held();
        let root = parent.path().join("files");
        fs::remove_file(root.join(MARKER)).unwrap();
        let id = Uuid::now_v7().to_string();

        let refused = disk.claim(&root, &id).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::ResourceBusy, "{refused}");
        assert!(waits(&refused), "{refused}");
        assert!(!refused.to_string().contains("another Marfa server"));
        // The witness: another server's lock is told apart.
        let other = folder_lock::lock_dir(folder_lock::open_dir(&root).unwrap());
        assert!(other.is_err());

        drop(held);
        disk.claim(&root, &id).unwrap().undo().unwrap();
    }

    #[test]
    fn an_adopt_of_a_folder_named_again_while_work_holds_its_lock_waits_though_it_was_never_found_gone()
     {
        let parent = TempDir::new().unwrap();
        let root = parent.path().join("files");
        let disk = Disk::open(&root, Place::BackupFiles, None).unwrap();
        let recorded = disk.id().to_string();
        let held = disk.hold().unwrap();
        let lent = Lent::default();
        lent.keep(disk.let_go());
        fs::remove_file(root.join(MARKER)).unwrap();
        let again = Disk::unmounted_beside(recorded, root.clone(), Place::BackupFiles, &lent);
        assert!(!held.is_gone());
        let id = Uuid::now_v7().to_string();

        let refused = again.claim(&root, &id).unwrap_err();
        assert!(waits(&refused), "{refused}");
        assert!(!refused.to_string().contains("another Marfa server"));

        drop(held);
        again.claim(&root, &id).unwrap().undo().unwrap();
    }

    #[test]
    fn an_adopt_refused_for_waiting_says_to_try_again_and_not_to_check_the_folder() {
        use crate::app::backups::adopt::not_claimed;
        let parent = TempDir::new().unwrap();
        let root = parent.path().join("files");
        let disk = Disk::open(&root, Place::BackupFiles, None).unwrap();
        let held = disk.hold().unwrap();
        let lent = Lent::default();
        lent.keep(disk.let_go());
        fs::remove_file(root.join(MARKER)).unwrap();
        let again = Disk::unmounted_beside(
            disk.id().to_string(),
            root.clone(),
            Place::BackupFiles,
            &lent,
        );
        let waiting = again.claim(&root, &Uuid::now_v7().to_string()).unwrap_err();
        assert!(waits(&waiting), "{waiting}");
        let refusal = not_claimed("the folder", &waiting);
        assert!(
            refusal.message.ends_with("Try again once that work ends."),
            "{}",
            refusal.message
        );
        assert!(!refusal.message.contains("writable"), "{}", refusal.message);

        // The witness: a folder that cannot be written is still told to be checked.
        let full = io::Error::other("no space left");
        let refusal = not_claimed("the folder", &full);
        assert!(
            refusal
                .message
                .contains("Check that the folder is writable"),
            "{}",
            refusal.message
        );
        drop(held);
    }

    #[test]
    fn a_pending_claim_that_waits_for_earlier_work_is_told_from_another_servers_lock() {
        let parent = TempDir::new().unwrap();
        let root = parent.path().join("files");
        let disk = Disk::open(&root, Place::BackupFiles, None).unwrap();
        let held = disk.hold().unwrap();
        let (id, lent) = (Uuid::now_v7().to_string(), Lent::default());
        lent.keep(disk.let_go());
        fs::remove_file(root.join(MARKER)).unwrap();
        fs::write(root.join(PENDING), &id).unwrap();

        let again = Disk::unmounted_beside(id.clone(), root.clone(), Place::BackupFiles, &lent);
        let earlier = again.reach().unwrap_err().unwrap();
        assert_eq!(earlier.kind(), io::ErrorKind::ResourceBusy, "{earlier}");
        assert!(waits(&earlier), "{earlier}");
        drop(held);
        assert!(again.reach().is_ok());

        // The witness: a lock of another server is `ResourceBusy` too, and does not wait.
        let other = parent.path().join("other");
        fs::create_dir(&other).unwrap();
        fs::write(other.join(PENDING), &id).unwrap();
        let server = folder_lock::lock_dir(folder_lock::open_dir(&other).unwrap()).unwrap();
        let alone = Disk::unmounted(id, other, Place::BackupFiles);
        let busy = alone.reach().unwrap_err().unwrap();
        assert_eq!(busy.kind(), io::ErrorKind::ResourceBusy, "{busy}");
        assert!(!waits(&busy), "{busy}");
        drop(server);
    }

    // A shell in a process group of its own attaches the image and detaches it once its input
    // closes, so the image goes on drop and when this process or its whole group is killed.
    #[cfg(target_os = "macos")]
    struct Mounted(std::process::Child);

    #[cfg(target_os = "macos")]
    impl Mounted {
        fn made(image: &Path) {
            let out = std::process::Command::new("hdiutil")
                .args([
                    "create", "-quiet", "-size", "8m", "-fs", "APFS", "-volname", "marfa",
                ])
                .arg(image)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }

        fn attach(image: &Path, at: &Path) -> Mounted {
            use std::io::BufRead as _;
            use std::os::unix::process::CommandExt as _;

            // The attach runs in the shell, so that a kill cannot land between it and the watch.
            let script = r#"trap '' PIPE
                hdiutil attach -quiet -noverify -nobrowse -noautoopen -mountpoint "$0" "$1" >&2 || exit
                echo
                read -r _
                hdiutil detach -quiet -force "$0""#;
            let mut holder = std::process::Command::new("/bin/sh")
                .args(["-c", script])
                .args([at, image])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .process_group(0)
                .spawn()
                .unwrap();
            let mut attached = String::new();
            std::io::BufReader::new(holder.stdout.as_mut().unwrap())
                .read_line(&mut attached)
                .unwrap();
            assert_eq!(attached, "\n", "the image did not attach");
            Mounted(holder)
        }
    }

    #[cfg(target_os = "macos")]
    impl Drop for Mounted {
        fn drop(&mut self) {
            // Waiting closes the shell's input first, and returns once the image is detached.
            let _ = self.0.wait();
        }
    }

    /// A disk that replaced the one a store holds can get its device and inode, so only a look
    /// at the store's own lock shows it is dead.
    #[test]
    #[cfg(target_os = "macos")]
    fn an_adopt_of_a_replacement_disk_with_the_old_disks_device_and_inode_takes_a_lock_of_its_own()
    {
        let parent = TempDir::new().unwrap();
        let (mount, root) = (
            parent.path().join("mount"),
            parent.path().join("mount/files"),
        );
        fs::create_dir(&mount).unwrap();
        let images = ["old", "new"].map(|name| parent.path().join(format!("{name}.dmg")));
        images.iter().for_each(|image| Mounted::made(image));

        // Another disk mounted meanwhile can take the number, so the test tries again.
        let (disk, _new) = (0..5)
            .find_map(|_| {
                let old = Mounted::attach(&images[0], &mount);
                let disk = Disk::open(&root, Place::BackupFiles, None).unwrap();
                let numbers = identity(&folder_lock::open_dir(&root).unwrap());
                drop(old);
                let new = Mounted::attach(&images[1], &mount);
                fs::create_dir_all(&root).unwrap();
                (identity(&folder_lock::open_dir(&root).unwrap()) == numbers).then_some((disk, new))
            })
            .expect("no replacement disk got the old disk's device and inode");

        let id = Uuid::now_v7().to_string();
        let claim = disk.claim(&root, &id).unwrap();
        assert!(claim.held());
        claim.undo().unwrap();
        assert!(!root.join(PENDING).exists());
    }

    #[test]
    fn a_lent_folder_that_is_gone_or_replaced_is_not_shared() {
        let parent = TempDir::new().unwrap();
        let root = parent.path().join("files");
        let disk = Disk::open(&root, Place::BackupFiles, None).unwrap();
        let held = disk.hold().unwrap();
        let lent = Lent::default();
        lent.keep(disk.let_go());
        assert!(Disk::shared_from(&root, &lent).is_some());

        let away = parent.path().join("away");
        fs::rename(&root, &away).unwrap();
        assert!(Disk::shared_from(&root, &lent).is_none());

        fs::create_dir(&root).unwrap();
        fs::copy(away.join(MARKER), root.join(MARKER)).unwrap();
        assert!(Disk::shared_from(&root, &lent).is_none());
        drop(held);
    }

    #[test]
    fn a_folder_lent_shared_found_gone_and_back_is_never_lent_again() {
        let parent = TempDir::new().unwrap();
        let root = parent.path().join("files");
        let disk = Disk::open(&root, Place::BackupFiles, None).unwrap();
        let held = disk.hold().unwrap();
        let lent = Lent::default();
        lent.keep(disk.let_go());
        let second = Disk::shared_from(&root, &lent).unwrap();
        assert!(Arc::ptr_eq(&held, &second.hold().unwrap()));

        let away = parent.path().join("away");
        fs::rename(&root, &away).unwrap();
        folder_lock::as_removed(|| assert!(second.unwritable().is_some()));
        fs::rename(&away, &root).unwrap();
        lent.keep(second.let_go());

        // The witness: the lock is still held, so no other store can open the folder.
        assert!(Disk::open(&root, Place::BackupFiles, None).is_err());
        let third = Disk::shared_from(&root, &lent).unwrap();
        let said = third.hold().unwrap_err();
        assert_eq!(said.kind(), io::ErrorKind::ResourceBusy, "{said}");
        assert!(third.unwritable().is_some_and(|found| found.waits));
        assert!(
            held.kept(&root).is_err(),
            "the backup wrote after it came back"
        );
        drop((held, second));
        assert!(third.hold().is_ok());
    }

    #[test]
    fn a_lent_folder_whose_lock_file_was_removed_on_a_share_is_not_shared() {
        folder_lock::on_a_network_share(|| {
            let parent = TempDir::new().unwrap();
            let root = parent.path().join("files");
            let disk = Disk::open(&root, Place::BackupFiles, None).unwrap();
            let held = disk.hold().unwrap();
            let lent = Lent::default();
            lent.keep(disk.let_go());
            assert!(Disk::shared_from(&root, &lent).is_some());
            let inode = fs::metadata(&root).unwrap().ino();

            fs::remove_file(root.join(LOCK)).unwrap();
            assert_eq!(fs::metadata(&root).unwrap().ino(), inode);
            assert!(Disk::shared_from(&root, &lent).is_none());
            drop(held);
        });
    }

    #[test]
    fn a_backup_places_nothing_once_another_stores_marker_is_in_the_folder() {
        let parent = TempDir::new().unwrap();
        let root = parent.path().join("files");
        let disk = Disk::open(&root, Place::BackupFiles, None).unwrap();
        let held = disk.hold().unwrap();
        assert!(held.kept(&root).is_ok());
        fs::write(root.join(MARKER), Uuid::now_v7().to_string()).unwrap();
        let refused = held.kept(&root).unwrap_err().to_string();
        assert!(refused.contains("this store's marker"), "{refused}");
    }

    #[test]
    fn a_fresh_folder_gets_a_marker_that_a_second_start_reads_back() {
        let dir = TempDir::new().unwrap();
        let first = Disk::open(&dir.path().join("blobs"), Place::Blobs, None).unwrap();
        let id = first.id().to_string();
        drop(first);
        let second = Disk::open(&dir.path().join("blobs"), Place::Blobs, None).unwrap();
        assert_eq!(second.id(), id);
        assert!(Uuid::parse_str(&id).is_ok());
    }

    #[test]
    fn a_folder_another_server_has_open_is_refused_and_keeps_its_tmp() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("blobs");
        let first = Disk::open(&root, Place::Blobs, None).unwrap();
        let half = root.join(TMP).join("half");
        fs::write(&half, b"half an upload").unwrap();
        let through = dir.path().join("through");
        std::os::unix::fs::symlink(dir.path(), &through).unwrap();
        for named in [root.clone(), through.join("blobs")] {
            let refused = Disk::open(&named, Place::Blobs, None).unwrap_err();
            assert_eq!(refused.status, 1);
            assert!(
                refused.message.contains("is open in another Marfa server"),
                "{}",
                refused.message
            );
            assert_eq!(fs::read(&half).unwrap(), b"half an upload");
        }
        drop(first);
        Disk::open(&root, Place::Blobs, None).unwrap();
        assert!(!half.exists());
    }

    #[test]
    fn a_backup_files_area_another_server_has_open_is_refused_in_its_own_words() {
        let dir = TempDir::new().unwrap();
        let area = dir.path().join("files").join("instance");
        let _first = Disk::open(&area, Place::BackupFiles, None).unwrap();
        let refused = Disk::open(&area, Place::BackupFiles, None).unwrap_err();
        assert!(
            refused
                .message
                .starts_with("The backup folder's files area")
                && refused.message.contains("is open in another Marfa server"),
            "{}",
            refused.message
        );
        let adopted = dir.path().join("adopted");
        fs::create_dir_all(&adopted).unwrap();
        let id = Uuid::now_v7().to_string();
        let _claimed = _first.claim(&adopted, &id).unwrap();
        let other = Disk::open(&dir.path().join("other"), Place::BackupFiles, None).unwrap();
        let again = other.claim(&adopted, &id).unwrap_err();
        assert!(
            again
                .to_string()
                .contains("is open in another Marfa server"),
            "{again}"
        );
    }

    #[test]
    fn a_claim_waits_beside_the_marker_until_it_is_promoted_or_undone() {
        let dir = TempDir::new().unwrap();
        let current = Disk::open(&dir.path().join("current"), Place::BackupFiles, None).unwrap();
        let area = dir.path().join("adopted");
        fs::create_dir(&area).unwrap();
        let id = Uuid::now_v7().to_string();

        let claim = current.claim(&area, &id).unwrap();
        assert_eq!(fs::read_to_string(area.join(PENDING)).unwrap(), id);
        assert!(!area.join(MARKER).exists());
        assert!(area.join(TMP).is_dir() && area.join(LOCK).is_file());
        assert!(Disk::open(&area, Place::BackupFiles, None).is_err());
        claim.undo().unwrap();
        drop(claim);
        assert!(!area.join(PENDING).exists());
        assert!(current.pending(&area).unwrap().is_none());

        drop(current.claim(&area, &id).unwrap());
        let found = current.pending(&area).unwrap().unwrap();
        assert_eq!(found.id(), id);
        let adopted = found.promote().unwrap();
        assert_eq!(adopted.id(), id);
        assert_eq!(fs::read_to_string(area.join(MARKER)).unwrap(), id);
        assert!(!area.join(PENDING).exists());
        assert!(adopted.pending(&area).unwrap().is_none());
        assert!(adopted.stage().is_ok());

        let elsewhere = dir.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        fs::write(elsewhere.join(MARKER), Uuid::now_v7().to_string()).unwrap();
        let refused = current.claim(&elsewhere, &id).unwrap_err();
        assert!(
            refused.to_string().contains("marker of another store"),
            "{refused}"
        );
        assert!(!elsewhere.join(PENDING).exists());
    }

    #[test]
    fn a_claim_on_a_full_disk_leaves_no_pending_marker_and_a_later_claim_succeeds() {
        let dir = TempDir::new().unwrap();
        let current = Disk::open(&dir.path().join("current"), Place::BackupFiles, None).unwrap();
        let area = dir.path().join("adopted");
        fs::create_dir(&area).unwrap();
        let id = Uuid::now_v7().to_string();

        let full = with_room(id.len() / 2, || current.claim(&area, &id)).unwrap_err();
        assert_eq!(full.raw_os_error(), Some(libc::ENOSPC), "{full}");
        assert!(!area.join(PENDING).exists());
        assert!(!area.join(MARKER).exists());
        assert!(current.pending(&area).unwrap().is_none());

        let claim = current.claim(&area, &id).unwrap();
        assert_eq!(fs::read_to_string(area.join(PENDING)).unwrap(), id);
        claim.undo().unwrap();
    }

    #[test]
    fn a_claim_of_the_folder_the_store_holds_takes_no_second_lock() {
        let dir = TempDir::new().unwrap();
        let area = dir.path().join("area");
        let current = Disk::open(&area, Place::BackupFiles, None).unwrap();
        let claim = current.claim(&area, current.id()).unwrap();
        assert!(Arc::ptr_eq(&claim.area, &current.area().unwrap()));
    }

    #[test]
    fn a_pending_marker_changed_before_its_promotion_is_not_promoted() {
        let dir = TempDir::new().unwrap();
        let current = Disk::open(&dir.path().join("current"), Place::BackupFiles, None).unwrap();
        let area = dir.path().join("adopted");
        fs::create_dir(&area).unwrap();
        let claim = current.claim(&area, &Uuid::now_v7().to_string()).unwrap();
        let other = Uuid::now_v7().to_string();
        fs::write(area.join(PENDING), &other).unwrap();
        assert!(claim.promote().is_err());
        assert!(!area.join(MARKER).exists());
        assert_eq!(fs::read_to_string(area.join(PENDING)).unwrap(), other);
    }

    #[test]
    fn a_folder_whose_lock_file_was_removed_or_replaced_is_still_refused_and_keeps_its_tmp() {
        for place in [Place::Blobs, Place::BackupFiles] {
            for replaced in [false, true] {
                let dir = TempDir::new().unwrap();
                let root = dir.path().join("area");
                let first = Disk::open(&root, place, None).unwrap();
                let half = half_written(&root);
                fs::remove_file(root.join(LOCK)).unwrap();
                if replaced {
                    let other = dir.path().join("other");
                    fs::write(&other, b"").unwrap();
                    fs::rename(&other, root.join(LOCK)).unwrap();
                }
                let refused = Disk::open(&root, place, None).unwrap_err();
                assert!(
                    refused.message.contains("is open in another Marfa server"),
                    "{place:?} {replaced}: {}",
                    refused.message
                );
                assert_eq!(fs::read(&half).unwrap(), b"left", "{place:?} {replaced}");
                // The witness: once the first lets go, a second open empties `tmp`.
                drop(first);
                Disk::open(&root, place, None).unwrap();
                assert!(!half.exists(), "{place:?} {replaced}");
            }
        }
    }

    fn entries(root: &Path) -> Vec<(PathBuf, u32)> {
        use std::os::unix::fs::MetadataExt as _;
        let mut found = Vec::new();
        let mut walking = vec![root.to_path_buf()];
        while let Some(folder) = walking.pop() {
            for entry in fs::read_dir(&folder).unwrap() {
                let path = entry.unwrap().path();
                let meta = fs::symlink_metadata(&path).unwrap();
                if meta.is_dir() {
                    walking.push(path.clone());
                }
                found.push((path, meta.mode()));
            }
        }
        found.sort();
        found
    }

    #[test]
    fn a_refused_open_changes_nothing_in_the_folder() {
        use std::os::unix::fs::PermissionsExt as _;
        for place in [Place::Blobs, Place::BackupFiles] {
            let dir = TempDir::new().unwrap();
            let root = dir.path().join("area");
            let _first = Disk::open(&root, place, None).unwrap();
            half_written(&root);
            fs::set_permissions(root.join(LOCK), fs::Permissions::from_mode(0o660)).unwrap();
            let before = entries(&root);
            assert!(Disk::open(&root, place, None).is_err());
            assert_eq!(entries(&root), before, "{place:?}");
        }
    }

    #[test]
    fn a_folder_renamed_and_replaced_by_a_copy_takes_no_write() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("blobs");
        let disk = Disk::open(&root, Place::Blobs, None).unwrap();
        let mut early = disk.stage().unwrap();
        early.append(b"staged before the move").unwrap();
        let moved = dir.path().join("moved");
        fs::rename(&root, &moved).unwrap();
        fs::create_dir(&root).unwrap();
        fs::copy(moved.join(MARKER), root.join(MARKER)).unwrap();
        let copy = entries(&root);
        assert!(disk.stage().is_err());
        assert!(disk.scratch().is_err());
        let hash = early.seal().unwrap();
        assert!(disk.publish(&mut early, &hash).is_err());
        assert!(disk.delete(&hash).is_err());
        assert!(disk.clear_tmp_before(std::time::SystemTime::now()).is_err());
        assert_eq!(entries(&root), copy, "the copy at the path was written");
        drop(early);
        assert!(fs::read_dir(moved.join(TMP)).unwrap().next().is_none());
    }

    #[test]
    fn a_lock_file_removed_or_replaced_while_the_folder_is_held_is_made_again() {
        for replaced in [false, true] {
            let dir = TempDir::new().unwrap();
            let root = dir.path().join("blobs");
            let disk = Disk::open(&root, Place::Blobs, None).unwrap();
            fs::remove_file(root.join(LOCK)).unwrap();
            if replaced {
                fs::write(root.join(LOCK), b"").unwrap();
            }
            assert!(disk.stage().is_ok(), "{replaced}");
            assert!(disk.lock_note().is_some(), "{replaced}");
            assert!(open_refused(&root), "{replaced}");
            // The witness: the lock file a second server would take is the one the store holds.
            assert!(matches!(
                crate::server_lock::take(&root.join(LOCK)),
                Err(Untaken::Held)
            ));
        }
    }

    #[test]
    fn a_folder_removed_and_put_back_with_its_marker_is_taken_again() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("blobs");
        let disk = Disk::open(&root, Place::Blobs, None).unwrap();
        fs::remove_dir_all(&root).unwrap();
        assert!(disk.stage().is_err());
        fs::create_dir(&root).unwrap();
        fs::write(root.join(MARKER), disk.id()).unwrap();
        let staged = disk.stage().unwrap();
        assert!(staged.exists());
        assert!(root.join(LOCK).is_file());
        assert!(open_refused(&root));
    }

    #[test]
    fn a_returned_blob_folder_is_made_private_through_the_descriptor_it_was_locked_by() {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("blobs");
        let id = left_marked(&root);
        fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();

        // The witness: a returned folder left in place is made private by the first write.
        let disk = Disk::unmounted(id.clone(), root.clone(), Place::Blobs);
        assert!(disk.stage().is_ok());
        assert_eq!(mode(&root), 0o700);
        drop(disk);

        fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
        let disk = Disk::unmounted(id.clone(), root.clone(), Place::Blobs);
        let moved = dir.path().join("moved");
        let (root_now, moved_now) = (root.clone(), moved.clone());
        between_lock_and_mode(move || {
            fs::rename(&root_now, &moved_now).unwrap();
            fs::create_dir(&root_now).unwrap();
            fs::set_permissions(&root_now, fs::Permissions::from_mode(0o755)).unwrap();
            fs::write(root_now.join(MARKER), &id).unwrap();
        });
        assert!(disk.stage().is_err());
        assert_eq!(mode(&root), 0o755, "the folder put at the path was changed");
        assert_eq!(mode(&moved), 0o700);
        assert_eq!(
            fs::read_dir(&root).unwrap().count(),
            1,
            "only the marker the test wrote"
        );
    }

    fn half_written(root: &Path) -> PathBuf {
        let half = root.join(TMP).join("half");
        fs::create_dir_all(root.join(TMP)).unwrap();
        fs::write(&half, b"left").unwrap();
        half
    }

    #[test]
    fn a_backup_files_area_on_a_file_system_without_locks_opens_unlocked_and_says_why() {
        for code in NO_LOCKS {
            let dir = TempDir::new().unwrap();
            let area = dir.path().join("area");
            let half = half_written(&area);
            let disk =
                without_locks_answering(code, || Disk::open(&area, Place::BackupFiles, None))
                    .unwrap();
            assert!(
                disk.unlocked()
                    .is_some_and(|why| why.contains("takes no locks")),
                "{code}: {:?}",
                disk.unlocked()
            );
            assert!(half.exists(), "{code}");

            let adopted = dir.path().join("adopted");
            fs::create_dir_all(&adopted).unwrap();
            let id = Uuid::now_v7().to_string();
            let claimed = without_locks_answering(code, || disk.claim(&adopted, &id)).unwrap();
            assert!(claimed.area.folder.unlocked_why().is_some(), "{code}");

            let blobs = dir.path().join("blobs");
            let half = half_written(&blobs);
            let refused = without_locks_answering(code, || Disk::open(&blobs, Place::Blobs, None))
                .unwrap_err();
            assert!(
                refused.message.contains("could not be locked"),
                "{code}: {}",
                refused.message
            );
            assert!(half.exists(), "{code}");
            let refused = without_locks_answering(code, || lock_blobs(&blobs)).unwrap_err();
            assert!(
                refused.message.contains("takes no locks"),
                "{code}: {}",
                refused.message
            );
        }
    }

    #[test]
    fn a_backup_files_area_without_locks_removes_nothing_it_did_not_make() {
        for code in NO_LOCKS {
            let dir = TempDir::new().unwrap();
            let area = dir.path().join("area");
            let half = half_written(&area);
            let disk =
                without_locks_answering(code, || Disk::open(&area, Place::BackupFiles, None))
                    .unwrap();
            assert!(disk.unlocked().is_some(), "{code}");
            assert_eq!(fs::read(&half).unwrap(), b"left", "{code}");
            assert_eq!(
                disk.clear_tmp_before(std::time::SystemTime::now()).ok(),
                Some(0),
                "{code}"
            );
            assert_eq!(fs::read(&half).unwrap(), b"left", "{code}");
        }
        // The witness: a locked area clears the same file.
        let dir = TempDir::new().unwrap();
        let area = dir.path().join("area");
        let disk = Disk::open(&area, Place::BackupFiles, None).unwrap();
        let half = half_written(&area);
        assert_eq!(
            disk.clear_tmp_before(std::time::SystemTime::now()).ok(),
            Some(1)
        );
        assert!(!half.exists());
    }

    #[test]
    fn a_backup_files_area_whose_lock_file_is_refused_refuses_the_start_and_keeps_its_tmp() {
        let dir = TempDir::new().unwrap();
        let area = dir.path().join("area");
        // The witness: the area opens, locked, while its lock file is one the server can take.
        drop(Disk::open(&area, Place::BackupFiles, None).unwrap());
        let half = half_written(&area);
        // What the lock file of a server running as another account fails too.
        fs::remove_file(area.join(LOCK)).unwrap();
        fs::create_dir(area.join(LOCK)).unwrap();
        let refused = Disk::open(&area, Place::BackupFiles, None).unwrap_err();
        assert!(
            refused
                .message
                .starts_with("The backup folder's files area")
                && refused.message.contains("its lock file"),
            "{}",
            refused.message
        );
        assert!(half.exists());
        let id = Uuid::now_v7().to_string();
        let current = Disk::open(&dir.path().join("current"), Place::BackupFiles, None).unwrap();
        let refused = current.claim(&area, &id).unwrap_err();
        assert!(refused.to_string().contains("its lock file"), "{refused}");
        assert!(half.exists());
    }

    #[test]
    fn a_start_empties_tmp_and_keeps_the_blobs() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("blobs");
        let disk = Disk::open(&root, Place::Blobs, None).unwrap();
        let mut staged = disk.stage().unwrap();
        staged.append(b"kept").unwrap();
        let hash = staged.seal().unwrap();
        disk.publish(&mut staged, &hash).unwrap();
        fs::write(root.join(TMP).join("half"), b"half an upload").unwrap();
        let kept = disk.path_of(&hash);
        drop(staged);
        drop(disk);
        Disk::open(&root, Place::Blobs, None).unwrap();
        assert!(fs::read_dir(root.join(TMP)).unwrap().next().is_none());
        assert_eq!(fs::read(&kept).unwrap(), b"kept");
        let hex = hash.hex();
        assert!(root.join(&hex[0..4]).join(hex).is_file());
    }

    #[test]
    fn staging_makes_a_missing_tmp_inside_the_marked_folder_and_never_the_folder() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("blobs");
        let disk = Disk::open(&root, Place::Blobs, None).unwrap();
        fs::remove_dir(root.join(TMP)).unwrap();
        let staged = disk.stage().unwrap();
        assert!(staged.exists());
        fs::remove_dir_all(root.join(TMP)).unwrap();
        assert!(disk.scratch().is_ok());
        fs::remove_dir_all(&root).unwrap();
        assert!(disk.stage().is_err());
        assert!(disk.scratch().is_err());
        assert!(!root.exists());
        fs::create_dir(&root).unwrap();
        assert!(disk.stage().is_err());
        assert!(!root.join(TMP).exists());
    }

    #[test]
    fn a_marker_that_is_not_an_id_stops_the_start() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join(MARKER), b"not an id").unwrap();
        assert!(Disk::open(dir.path(), Place::Blobs, None).is_err());
    }

    #[test]
    fn a_staged_file_goes_with_its_upload_unless_it_was_placed() {
        let dir = TempDir::new().unwrap();
        let disk = Disk::open(dir.path(), Place::Blobs, None).unwrap();
        let mut dropped = disk.stage().unwrap();
        dropped.append(b"half").unwrap();
        drop(dropped);
        assert!(fs::read_dir(dir.path().join(TMP)).unwrap().next().is_none());
    }

    #[tokio::test]
    async fn a_staged_file_dropped_on_the_runtime_is_removed_off_it() {
        let dir = TempDir::new().unwrap();
        let disk = Disk::open(dir.path(), Place::Blobs, None).unwrap();
        let mut dropped = disk.stage().unwrap();
        dropped.append(b"half").unwrap();
        drop(dropped);
        for _ in 0..100 {
            if fs::read_dir(dir.path().join(TMP)).unwrap().next().is_none() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("the staged file was not removed");
    }

    #[test]
    fn a_probe_changes_nothing_and_a_folder_without_its_marker_is_unreachable() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("blobs");
        assert_eq!(Disk::probe(&root, Place::Blobs).unwrap(), Found::Missing);
        assert!(!root.exists());
        fs::create_dir(&root).unwrap();
        assert_eq!(Disk::probe(&root, Place::Blobs).unwrap(), Found::Unmarked);
        let disk = Disk::open(&root, Place::Blobs, None).unwrap();
        assert_eq!(Disk::probe(&root, Place::Blobs).unwrap(), Found::Marked);
        assert!(disk.reachable());
        fs::remove_file(root.join(MARKER)).unwrap();
        assert!(!disk.reachable());
        let hash = Hash::from_digest(&Sha256::digest(b"x"));
        assert!(disk.size_of(&hash).is_err());
        assert!(disk.delete(&hash).is_err());
    }

    fn left_marked(root: &Path) -> String {
        Disk::open(root, Place::Blobs, None)
            .unwrap()
            .id()
            .to_string()
    }

    fn open_refused(root: &Path) -> bool {
        Disk::open(root, Place::Blobs, None)
            .is_err_and(|refused| refused.message.contains("is open in another Marfa server"))
    }

    #[test]
    fn a_returned_blob_folder_is_locked_by_the_first_write_and_not_by_a_read() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("blobs");
        let id = left_marked(&root);
        let disk = Disk::unmounted(id, root.clone(), Place::Blobs);
        assert!(disk.reachable());
        assert!(
            disk.size_of(&Hash::from_digest(&Sha256::digest(b"x")))
                .is_ok()
        );
        assert!(!open_refused(&root), "the witness: a read took no lock");
        let staged = disk.stage().unwrap();
        assert!(open_refused(&root));
        assert!(staged.exists());
    }

    #[test]
    fn a_returned_blob_folder_another_server_holds_is_read_and_not_written_until_it_ends() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("blobs");
        let id = left_marked(&root);
        let disk = Disk::unmounted(id, root.clone(), Place::Blobs);
        let other = Disk::open(&root, Place::Blobs, None).unwrap();
        let hash = Hash::from_digest(&Sha256::digest(b"x"));
        assert!(disk.reachable());
        assert!(disk.size_of(&hash).is_ok());
        assert!(disk.unwritable().is_some());
        assert!(disk.stage().is_err());
        assert!(disk.scratch().is_err());
        assert!(disk.delete(&hash).is_err());
        assert!(disk.clear_tmp_before(std::time::SystemTime::now()).is_err());
        drop(other);
        assert!(disk.unwritable().is_none());
        assert!(open_refused(&root), "the look took the lock");
        assert!(disk.stage().is_ok());
    }

    #[test]
    fn only_a_folder_with_the_marker_gets_a_lock_file_when_it_is_awaited() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("blobs");
        fs::create_dir(&root).unwrap();
        let id = Uuid::now_v7().to_string();
        let disk = Disk::unmounted(id.clone(), root.clone(), Place::Blobs);
        assert!(disk.stage().is_err());
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
        // The witness: the same write makes the lock file once the marker is there.
        fs::write(root.join(MARKER), &id).unwrap();
        assert!(disk.stage().is_ok());
        assert!(root.join(LOCK).is_file());
    }

    #[test]
    fn a_store_let_go_takes_no_lock_and_writes_nothing_when_its_folder_returns() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("blobs");
        let id = left_marked(&root);
        let disk = Disk::unmounted(id.clone(), root.clone(), Place::Blobs);
        disk.let_go();
        let before = entries(&root);
        assert!(disk.stage().is_err());
        assert!(!open_refused(&root));
        assert_eq!(entries(&root), before);
        // The witness: the same store not let go takes the folder by its first write.
        let kept = Disk::unmounted(id, root.clone(), Place::Blobs);
        assert!(kept.stage().is_ok());
        assert!(open_refused(&root));
    }

    #[test]
    fn a_store_let_go_keeps_its_lock_until_a_write_under_way_ends() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("blobs");
        let disk = Disk::open(&root, Place::Blobs, None).unwrap();
        let mut staged = disk.stage().unwrap();
        disk.let_go();
        assert!(open_refused(&root));
        staged.append(b"under way").unwrap();
        drop(staged);
        assert!(!open_refused(&root));
    }

    #[test]
    fn a_returned_blob_folder_on_a_file_system_without_locks_is_not_written() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("blobs");
        let id = left_marked(&root);
        let disk = Disk::unmounted(id, root, Place::Blobs);
        assert!(without_locks(|| disk.stage()).is_err());
        assert!(without_locks(|| disk.unwritable()).is_some());
    }

    #[test]
    fn a_returned_files_area_holding_only_its_own_claim_takes_it_as_its_marker() {
        let dir = TempDir::new().unwrap();
        let id = Uuid::now_v7().to_string();
        // The witness: a claim for another store is left as it is, and nothing is made.
        let other = dir.path().join("other");
        fs::create_dir_all(&other).unwrap();
        let foreign = Uuid::now_v7().to_string();
        fs::write(other.join(PENDING), &foreign).unwrap();
        let disk = Disk::unmounted(id.clone(), other.clone(), Place::BackupFiles);
        assert!(disk.stage().is_err());
        assert_eq!(fs::read_to_string(other.join(PENDING)).unwrap(), foreign);
        assert!(!other.join(MARKER).exists());
        assert!(!other.join(LOCK).exists());

        let area = dir.path().join("area");
        fs::create_dir_all(&area).unwrap();
        fs::write(area.join(PENDING), &id).unwrap();
        let disk = Disk::unmounted(id.clone(), area.clone(), Place::BackupFiles);
        let mut staged = disk.stage().unwrap();
        staged.append(b"copied").unwrap();
        assert_eq!(fs::read_to_string(area.join(MARKER)).unwrap(), id);
        assert!(!area.join(PENDING).exists());
        assert!(disk.reachable());
    }

    #[test]
    fn a_claim_another_server_holds_the_folder_of_is_busy_and_not_missing() {
        let dir = TempDir::new().unwrap();
        let area = dir.path().join("area");
        fs::create_dir_all(&area).unwrap();
        let id = Uuid::now_v7().to_string();
        fs::write(area.join(PENDING), &id).unwrap();
        let disk = Disk::unmounted(id, area.clone(), Place::BackupFiles);
        let other = folder_lock::lock_dir(folder_lock::open_dir(&area).unwrap()).unwrap();

        let busy = disk.reach().unwrap_err().unwrap();
        assert_eq!(busy.kind(), io::ErrorKind::ResourceBusy, "{busy}");
        assert!(busy.to_string().contains("is open in another Marfa server"));
        assert!(!area.join(MARKER).exists());

        let missing = Disk::unmounted(Uuid::now_v7().to_string(), area.clone(), Place::BackupFiles);
        assert!(missing.reach().unwrap_err().is_none());

        drop(other);
        assert!(disk.reach().is_ok());
    }

    #[test]
    fn a_rehash_finds_an_altered_file_and_a_missing_one() {
        let dir = TempDir::new().unwrap();
        let disk = Disk::open(dir.path(), Place::Blobs, None).unwrap();
        let mut staged = disk.stage().unwrap();
        staged.append(b"kept bytes").unwrap();
        let hash = staged.seal().unwrap();
        disk.publish(&mut staged, &hash).unwrap();
        assert_eq!(disk.rehash(&hash, false).unwrap(), Some((10, hash.clone())));
        let changed = Hash::from_digest(&Sha256::digest(b"\x94ept bytes"));
        assert_eq!(disk.rehash(&hash, true).unwrap(), Some((10, changed)));
        fs::write(disk.path_of(&hash), b"kept bytez").unwrap();
        assert_ne!(disk.rehash(&hash, false).unwrap().unwrap().1, hash);
        disk.delete(&hash).unwrap();
        disk.delete(&hash).unwrap();
        assert_eq!(disk.rehash(&hash, false).unwrap(), None);
    }

    #[test]
    fn a_file_missing_because_the_folder_went_away_is_unreachable_not_missing() {
        let dir = TempDir::new().unwrap();
        let disk = Disk::open(dir.path(), Place::Blobs, None).unwrap();
        let hash = Hash::from_digest(&Sha256::digest(b"never kept"));
        assert_eq!(disk.rehash(&hash, false).unwrap(), None);
        let unmounted = disk.judged(|held| {
            fs::remove_file(dir.path().join(MARKER))?;
            hashed_in(held, &hash, false)
        });
        assert!(unmounted.is_err(), "{unmounted:?}");
    }

    #[test]
    fn a_copy_is_judged_by_the_folder_taken_however_the_path_changes_during_the_look() {
        let parent = TempDir::new().unwrap();
        let (root, away) = (parent.path().join("blobs"), parent.path().join("away"));
        let disk = Disk::open(&root, Place::Blobs, None).unwrap();
        let mut staged = disk.stage().unwrap();
        staged.append(b"kept").unwrap();
        let hash = staged.seal().unwrap();
        disk.publish(&mut staged, &hash).unwrap();
        let stand_in = || {
            fs::rename(&root, &away).unwrap();
            fs::create_dir(&root).unwrap();
            fs::copy(away.join(MARKER), root.join(MARKER)).unwrap();
        };
        let put_back = || {
            fs::remove_dir_all(&root).unwrap();
            fs::rename(&away, &root).unwrap();
        };

        let through = disk.judged(|held| {
            stand_in();
            // The witness: the path holds no such file now.
            assert!(!disk.path_of(&hash).exists());
            let found = hashed_in(held, &hash, false);
            put_back();
            found
        });
        assert_eq!(through.unwrap(), Some((4, hash.clone())));

        let left = disk.judged(|_| {
            stand_in();
            Ok(())
        });
        assert!(left.is_err());
        assert!(disk.reachable());
        assert!(disk.rehash(&hash, false).is_err());
        assert!(disk.judged_size(&hash).is_err());
        put_back();
        assert_eq!(disk.judged_size(&hash).unwrap(), Some(4));
    }

    #[test]
    fn only_files_staged_before_the_cut_are_cleared_from_tmp() {
        let dir = TempDir::new().unwrap();
        let disk = Disk::open(dir.path(), Place::Blobs, None).unwrap();
        fs::write(dir.path().join(TMP).join("not an id"), b"stray").unwrap();
        let early = disk.stage().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let cut = std::time::SystemTime::now();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let late = disk.stage().unwrap();
        assert_eq!(disk.clear_tmp_before(cut).unwrap(), 2);
        assert!(!early.exists());
        assert!(late.exists());
        fs::remove_file(dir.path().join(MARKER)).unwrap();
        assert!(disk.clear_tmp_before(cut).is_err());
    }

    #[test]
    fn a_second_publish_of_the_same_bytes_discards_its_staged_file() {
        let dir = TempDir::new().unwrap();
        let disk = Disk::open(dir.path(), Place::Blobs, None).unwrap();
        let mut hashes = Vec::new();
        for _ in 0..2 {
            let mut staged = disk.stage().unwrap();
            staged.append(b"same bytes").unwrap();
            let hash = staged.seal().unwrap();
            disk.publish(&mut staged, &hash).unwrap();
            hashes.push(hash);
        }
        assert_eq!(hashes[0], hashes[1]);
        assert!(fs::read_dir(dir.path().join(TMP)).unwrap().next().is_none());
        assert_eq!(fs::read(disk.path_of(&hashes[0])).unwrap(), b"same bytes");
    }
}
