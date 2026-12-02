//! The backup folder the owner names: each backup's manifest under `backups/<instance id>/`, the
//! parts manifests name under `backup-parts/<instance id>/`, and a copy of each file under
//! `files/<instance id>/`, a disk store of its own.

use std::collections::BTreeSet;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirEntryExt as _, MetadataExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock, Weak};
use std::time::{Duration, SystemTime};

use futures_util::StreamExt;
use futures_util::stream;
use uuid::Uuid;

use super::disk::{self, Disk, Lent, Place};
use super::hash::Hash;
use super::rows;
use super::store::ByteStream;
use crate::app::faults::{FAIL_BACKUP_FOLDER_WRITE, Faults};
use crate::app::fingerprint::Fingerprint;
use crate::db::Db;
use crate::failure::Failure;
use crate::folder_lock;

pub const BACKUPS: &str = "backups";
pub const PARTS: &str = "backup-parts";
pub const FILES: &str = "files";
const PARTIAL: &str = ".partial";

/// The files area's lock, which keeps other servers out of the backup folder while it is kept.
pub type Lock = Arc<disk::Area>;

/// The two folders per instance a backup is written to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    Backups,
    Parts,
}

impl Area {
    pub fn name(self) -> &'static str {
        match self {
            Area::Backups => BACKUPS,
            Area::Parts => PARTS,
        }
    }
}

#[derive(Debug)]
pub struct Folder {
    root: PathBuf,
    instance: String,
    /// Replaced only when the owner adopts a folder whose files area lost its marker.
    files: RwLock<Arc<Disk>>,
    /// The files area with its links resolved when opened, so every path to it shares one claim.
    claim_key: PathBuf,
    /// The store id of an adopt's claim for a store the record does not name, kept since the
    /// files area takes no locks and the claim may be another server's.
    kept: Mutex<Option<String>>,
    /// An adopt's claim that did not settle, held with its lock until a follow settles it.
    unsettled: Mutex<Option<disk::Claim>>,
    /// A temporary file staged before this is a leftover of a process that ended.
    started: SystemTime,
    /// The lock a backup writing here holds, for its writes once the store lets the folder go.
    writing: Mutex<Weak<disk::Area>>,
}

/// A timed-out claim outlives its caller and may share its area with a reopened folder.
static CLAIMING: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

fn claiming() -> std::sync::MutexGuard<'static, BTreeSet<PathBuf>> {
    CLAIMING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Ends an area's claim when its blocking work ends or never runs.
struct Claiming(PathBuf);

impl Drop for Claiming {
    fn drop(&mut self) {
        claiming().remove(&self.0);
    }
}

/// Why work on the files area through [`Folder::within`] gave no answer.
#[derive(Debug, PartialEq, Eq)]
pub enum Unanswered {
    /// Other work on the area has not ended, so this work never started.
    Busy,
    /// The work did not answer in time; it goes on, and what it answers goes to its `abandon`.
    Late,
}

/// What the folder holds when the owner asks to adopt it.
#[derive(Debug, PartialEq, Eq)]
pub enum Adoptable {
    /// Its files area holds this store's marker, so there is nothing to adopt.
    Held,
    /// The folder `backup_path` names is not there.
    Missing,
    /// Its files area holds the marker of the store with this id.
    Foreign(String),
    /// Its files area takes no locks and holds the claim of another adopt, for the store with
    /// this id.
    Claimed(String),
    /// Its files area holds no marker.
    Unmarked,
}

fn born(meta: &Metadata) -> Option<String> {
    let born = meta
        .created()
        .ok()?
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()?;
    Some(format!("{}.{:09}", born.as_secs(), born.subsec_nanos()))
}

/// Names the operating system or a desktop gives entries it makes in any folder it opens.
fn made_by_the_system(name: &str) -> bool {
    name.starts_with("._")
        || name.starts_with(".Trash")
        || matches!(
            name,
            ".DS_Store"
                | ".Spotlight-V100"
                | ".fseventsd"
                | ".TemporaryItems"
                | ".DocumentRevisions-V100"
                | ".apdisk"
                | ".VolumeIcon.icns"
                | ".localized"
                | ".com.apple.timemachine.donotpresent"
                | ".directory"
                | ".hidden"
        )
}

fn kind_of(kind: fs::FileType) -> &'static str {
    if kind.is_dir() {
        "d"
    } else if kind.is_file() {
        "f"
    } else if kind.is_symlink() {
        "l"
    } else {
        "o"
    }
}

type Entry = (String, &'static str, u64);

/// The entries of `folder` but `own` and the system's, by name, kind and inode, sorted; `None`
/// where `folder` is not there.
fn entries_of(folder: &Path, own: &[&str]) -> io::Result<Option<Vec<Entry>>> {
    let listed = match fs::read_dir(folder) {
        Ok(listed) => listed,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut found = Vec::new();
    for entry in listed {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if own.contains(&name.as_str()) || made_by_the_system(&name) {
            continue;
        }
        let kind = match entry.file_type() {
            Ok(kind) => kind_of(kind),
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        found.push((name, kind, entry.ino()));
    }
    found.sort_unstable();
    Ok(Some(found))
}

fn add_entries(print: &mut Fingerprint, found: Option<&[Entry]>) {
    let found = found.unwrap_or_default();
    print.number(i64::try_from(found.len()).unwrap_or(i64::MAX));
    for (name, kind, ino) in found {
        print.text(name).text(kind).text(&ino.to_string());
    }
}

/// Whether `path` is missing, or a folder on `device` that holds nothing in `inside`, which
/// adopting fills the same as one the claim makes. Not following a symbolic link, so a link or
/// another volume in its place is not empty.
fn empty_place(path: &Path, device: u64, inside: Option<&[Entry]>) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            Ok(meta.is_dir() && meta.dev() == device && inside.is_some_and(<[Entry]>::is_empty))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error),
    }
}

/// Adds `path` as absent where it is `empty`, and otherwise by kind, device and inode.
fn add_place(print: &mut Fingerprint, path: &Path, empty: bool) -> io::Result<()> {
    if empty {
        print.text("absent");
        return Ok(());
    }
    let meta = fs::symlink_metadata(path)?;
    print
        .text(kind_of(meta.file_type()))
        .text(&meta.dev().to_string())
        .text(&meta.ino().to_string());
    Ok(())
}

fn started(error: impl std::fmt::Display) -> Failure {
    Failure::start(error.to_string())
}

/// `path` with its symbolic links resolved as far as it exists.
fn resolved(path: &Path) -> PathBuf {
    let mut existing = path;
    let mut rest = Vec::new();
    loop {
        if let Ok(found) = fs::canonicalize(existing) {
            return rest.iter().rev().fold(found, |path, part| path.join(part));
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_os_string());
                existing = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// What a settlement did with an adopt's claim.
enum Settled {
    Promoted(Disk),
    Undone,
    /// A claim for a store the record does not name, in a files area that takes no locks.
    Kept(String),
    /// A claim no record names.
    Unrecorded,
}

/// Settles `claim`, held under its files area's lock, against `recorded`, the store the record
/// names there: promoted where it is that store, and otherwise removed, unless the area takes
/// no locks and the claim may be another server's. It blocks.
fn settled(claim: &disk::Claim, recorded: Option<&str>) -> io::Result<Settled> {
    match recorded {
        Some(recorded) if claim.id() == recorded => {
            let promoted = claim.promote()?;
            tracing::info!("The backup folder took the store an earlier adopt recorded");
            Ok(Settled::Promoted(promoted))
        }
        Some(_) => Ok(match given_up(claim)? {
            Some(id) => Settled::Kept(id),
            None => Settled::Undone,
        }),
        None => {
            tracing::warn!("The backup folder holds a claim no record names, and it was kept");
            Ok(Settled::Unrecorded)
        }
    }
}

/// Removes `claim`, which the record does not name, unless its files area takes no locks: the
/// claim there may since be another server's, so it is kept and its store id answered. It blocks.
fn given_up(claim: &disk::Claim) -> io::Result<Option<String>> {
    if let Some(why) = claim.unlocked() {
        tracing::warn!(
            reason = %why,
            "The backup folder keeps an adopt's claim the record does not name, since it is not \
             locked and the claim may be another server's"
        );
        return Ok(Some(claim.id().to_string()));
    }
    claim.undo()?;
    tracing::info!("The backup folder's claim by an adopt that did not finish was undone");
    Ok(None)
}

/// The store the record names at the files area `area`, where an adopt left its claim there
/// before it could make it the marker, and the id of a claim kept for another store. It blocks.
fn settled_at_start(area: &Path, recorded: &str) -> (Option<Disk>, Option<String>) {
    let waiting = Disk::unmounted(recorded.to_string(), area.to_path_buf(), Place::BackupFiles);
    let settled = match waiting.pending(area) {
        Ok(Some(claim)) => settled(&claim, Some(recorded)),
        Ok(None) => return (None, None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return (None, None),
        Err(error) => Err(error),
    };
    match settled {
        Ok(Settled::Promoted(disk)) => (Some(disk), None),
        Ok(Settled::Kept(id)) => (None, Some(id)),
        Ok(Settled::Undone | Settled::Unrecorded) => (None, None),
        Err(error) => {
            tracing::warn!(%error, "The backup folder's claim by an earlier adopt was not settled");
            (None, None)
        }
    }
}

/// Refuses a folder inside one the instance keeps its data in, since it goes with the data.
pub fn outside(root: &Path, data: &[(&str, &Path)]) -> Result<(), Failure> {
    let folder = resolved(root);
    for (what, dir) in data {
        let dir = resolved(dir);
        if folder.starts_with(&dir) {
            return Err(Failure::start(format!(
                "backup_path names {}, which is inside the {what} {}. A backup there is lost \
                 with what it backs up: name a folder outside it, best on another disk.",
                root.display(),
                dir.display()
            )));
        }
    }
    Ok(())
}

impl Folder {
    /// Takes the named folder, which must exist, making only `files/<instance id>/` inside it.
    /// A folder whose files area went away since the server recorded it, such as a disk that
    /// did not mount, is kept as it is, and each backup fails until it is back or the owner
    /// adopts the folder there now.
    pub async fn open(
        db: &Db,
        root: &Path,
        instance: &str,
        lent: &Arc<Lent>,
    ) -> Result<Folder, Failure> {
        let area = root.join(FILES).join(instance);
        let probed = area.clone();
        let (found, claim_key) = tokio::task::spawn_blocking(move || {
            Disk::probe(&probed, Place::BackupFiles).map(|found| (found, resolved(&probed)))
        })
        .await
        .map_err(started)??;
        let mut kept = None;
        let files = if found == disk::Found::Marked {
            let (opened, lent) = (area.clone(), lent.clone());
            tokio::task::spawn_blocking(move || match Disk::shared_from(&opened, &lent) {
                Some(shared) => Ok(shared),
                None => Disk::open(&opened, Place::BackupFiles, None),
            })
            .await
            .map_err(started)??
        } else {
            let locator = area.display().to_string();
            let recorded = db
                .read(move |tx| rows::folder_at(tx, &locator))
                .await
                .map_err(started)?;
            match recorded {
                Some(id) => {
                    let (settling, recorded) = (area.clone(), id.clone());
                    let (promoted, left) =
                        tokio::task::spawn_blocking(move || settled_at_start(&settling, &recorded))
                            .await
                            .map_err(started)?;
                    kept = left;
                    match promoted {
                        Some(promoted) => promoted,
                        None => {
                            tracing::warn!(
                                folder = %root.display(),
                                "The backup folder is not there, or does not hold this instance's \
                                 files; backups fail until its disk is mounted, or `marfa backups \
                                 folder adopt` takes a disk that replaced it"
                            );
                            Disk::unmounted_beside(id, area, Place::BackupFiles, lent)
                        }
                    }
                }
                None => {
                    let (made, opened) = (root.to_path_buf(), area.clone());
                    tokio::task::spawn_blocking(move || {
                        if !made.is_dir() {
                            return Err(Failure::start(format!(
                                "backup_path names {}, which does not exist. Create it, or \
                                 mount the disk it is on: the server makes only the folders \
                                 inside it.",
                                made.display()
                            )));
                        }
                        make_inside(&made.join(FILES)).map_err(|error| {
                            Failure::start(format!(
                                "The backup folder {} took no files folder: {error}",
                                made.display()
                            ))
                        })?;
                        Disk::open(&opened, Place::BackupFiles, None)
                    })
                    .await
                    .map_err(started)??
                }
            }
        };
        Ok(Folder {
            root: root.to_path_buf(),
            instance: instance.to_string(),
            files: RwLock::new(Arc::new(files)),
            claim_key,
            kept: Mutex::new(kept),
            unsettled: Mutex::new(None),
            #[allow(
                clippy::disallowed_methods,
                reason = "compared with files' modification times, which are the host's time"
            )]
            started: SystemTime::now(),
            writing: Mutex::default(),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn files(&self) -> Arc<Disk> {
        self.files
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Lets another server take the folder once the backup under way ends. Answers the locks that
    /// hold it until then, for a store opened on the same folder again to share or wait for.
    pub fn let_go(&self) -> Vec<Weak<disk::Area>> {
        self.unsettled
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        self.files().let_go()
    }

    /// Takes the folder for a backup: its lock is held, and its writes here go on, until the
    /// answer is dropped, even once the destination changes. It blocks.
    pub fn hold(&self) -> io::Result<Lock> {
        let lock = self.files().hold()?;
        *self.writing.lock().unwrap_or_else(PoisonError::into_inner) = Arc::downgrade(&lock);
        Ok(lock)
    }

    /// The lock one write under `backups/` or `backup-parts/` is made under, which it keeps to
    /// its end, since the caller may stop waiting for it first. A backup's own lock is never
    /// exchanged for another, and is checked first: the check proves that the folder at the path
    /// is the one the lock was taken on, not that a network share still honors the lock.
    fn writing(&self) -> io::Result<Lock> {
        let held = self
            .writing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .upgrade();
        match held {
            Some(lock) => {
                lock.kept(&self.area())?;
                Ok(lock)
            }
            None => self.files().hold(),
        }
    }

    /// Whether the folder is the one the server took: its files area holds this store's marker,
    /// taken from the claim of an adopt that recorded the store where it still waits. It blocks.
    pub fn reachable(&self) -> bool {
        self.files().reached()
    }

    /// This instance's files area.
    pub fn area(&self) -> PathBuf {
        self.root.join(FILES).join(&self.instance)
    }

    /// Whether the files area holds the marker of the store `id`; `None` where it cannot be read.
    /// It blocks.
    pub fn holds_marker(&self, id: &str) -> Option<bool> {
        Disk::marked(&self.area())
            .ok()
            .map(|found| found.as_deref() == Some(id))
    }

    /// What adopting would take: the folder, by device, inode and birth time; `files/` and this
    /// instance's files area, each absent or by kind, device and inode; and the entries of all
    /// three, by name, kind and inode. The entries the operating system makes and the server's
    /// own are left out. Either folder reads as absent where it is missing or an empty folder on
    /// the backup folder's own device, as the claim makes it. It blocks.
    pub fn fingerprint(&self) -> io::Result<String> {
        let meta = fs::metadata(&self.root)?;
        let (files, area) = (self.root.join(FILES), self.area());
        let in_root = entries_of(&self.root, &[FILES])?;
        let in_files = entries_of(&files, &[&self.instance])?;
        let in_area = entries_of(
            &area,
            &[disk::MARKER, disk::PENDING, folder_lock::LOCK, disk::TMP],
        )?;
        let area_empty = empty_place(&area, meta.dev(), in_area.as_deref())?;
        let files_empty = area_empty && empty_place(&files, meta.dev(), in_files.as_deref())?;
        let mut print = Fingerprint::new("backup folder");
        print
            .text(&meta.dev().to_string())
            .text(&meta.ino().to_string())
            .maybe(born(&meta).as_deref());
        add_entries(&mut print, in_root.as_deref());
        add_place(&mut print, &files, files_empty)?;
        add_entries(&mut print, in_files.as_deref());
        add_place(&mut print, &area, area_empty)?;
        add_entries(&mut print, in_area.as_deref());
        Ok(print.finish())
    }

    /// What adopting the folder would meet. It blocks.
    pub fn adoptable(&self) -> io::Result<Adoptable> {
        if self.reachable() {
            return Ok(Adoptable::Held);
        }
        if !self.root.is_dir() {
            return Ok(Adoptable::Missing);
        }
        let area = self.area();
        match Disk::marked(&area) {
            Ok(Some(id)) => return Ok(Adoptable::Foreign(id)),
            Ok(None) => {}
            Err(failure) => return Err(io::Error::other(failure.message)),
        }
        Ok(match Disk::claimed_unlocked(&area)? {
            Some(id) => Adoptable::Claimed(id),
            None => Adoptable::Unmarked,
        })
    }

    /// Whether work on the files area started through [`Folder::within`] has not ended.
    pub fn claim_unended(&self) -> bool {
        claiming().contains(&self.claim_key)
    }

    /// Runs `work` on the files area off the runtime, one piece of work per area at a time, and
    /// answers it within `deadline`. A timeout does not cancel the work: what it answers after
    /// the caller stopped waiting goes to `abandon`, while the area is still held. An answer
    /// carries the area's hold, so the area is free again once `within` answers.
    pub async fn within<T: Send + 'static>(
        self: &Arc<Self>,
        deadline: Duration,
        work: impl FnOnce(&Folder) -> io::Result<T> + Send + 'static,
        abandon: impl FnOnce(T) + Send + 'static,
    ) -> Result<io::Result<T>, Unanswered> {
        if !claiming().insert(self.claim_key.clone()) {
            return Err(Unanswered::Busy);
        }
        let (folder, claiming) = (self.clone(), Claiming(self.claim_key.clone()));
        let (answer, mut answered) = tokio::sync::oneshot::channel();
        tokio::task::spawn_blocking(move || {
            if let Err((Ok(left), _claiming)) = answer.send((work(&folder), claiming)) {
                abandon(left);
            }
        });
        tokio::select! {
            biased;
            answer = &mut answered => Ok(answer.map_or_else(
                |_| Err(io::Error::other("work on the backup folder ended without an answer")),
                |(answer, _claiming)| answer,
            )),
            () = tokio::time::sleep(deadline) => {
                answered.close();
                answered
                    .try_recv()
                    .map(|(answer, _claiming)| answer)
                    .map_err(|_| Unanswered::Late)
            }
        }
    }

    /// Claims the files area for the store `id`, making the folders it is in where they are
    /// missing. It blocks.
    pub fn claim(&self, id: &str) -> io::Result<disk::Claim> {
        if !self.root.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "the backup folder is not there",
            ));
        }
        let area = self.area();
        make_inside(&self.root.join(FILES))?;
        make_inside(&area)?;
        self.files().claim(&area, id)
    }

    /// Gives up `claim`, an adopt's own claim that recorded nothing, and answers whether it was
    /// kept, as a claim in a files area that takes no locks is. It blocks.
    pub fn give_up(&self, claim: &disk::Claim) -> io::Result<bool> {
        let Some(id) = given_up(claim)? else {
            return Ok(false);
        };
        *self.kept.lock().unwrap_or_else(PoisonError::into_inner) = Some(id);
        Ok(true)
    }

    /// Makes `claim`, an adopt's own claim that recorded its store, the files area's marker and
    /// its store, and answers `read`, run on the folder once the marker is written and before
    /// the store is in use. A claim that could not be promoted is held until a follow settles it.
    /// It blocks.
    pub fn promote<T>(
        &self,
        claim: disk::Claim,
        read: impl FnOnce(&Folder) -> T,
    ) -> (io::Result<()>, T) {
        let promoted = claim.promote();
        let read = read(self);
        match promoted {
            Ok(disk) => {
                self.swap(disk);
                (Ok(()), read)
            }
            Err(error) => {
                self.hold_unsettled(claim);
                (Err(error), read)
            }
        }
    }

    /// Holds `claim`, with its files area's lock, for the next follow to settle against the
    /// record, while the folder still holds it. One the folder no longer holds is let go, so
    /// the next follow settles from what the area holds and does not try the claim again for
    /// good.
    pub fn hold_unsettled(&self, claim: disk::Claim) {
        if !claim.waits() {
            tracing::warn!(
                "The backup folder no longer holds an adopt's claim, so the claim was let go"
            );
            return;
        }
        *self
            .unsettled
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(claim);
    }

    /// Makes `disk` the files area's store, and lets the one it replaces go.
    pub fn swap(&self, disk: Disk) {
        disk.wait_for(self.files().locks());
        let old = std::mem::replace(
            &mut *self.files.write().unwrap_or_else(PoisonError::into_inner),
            Arc::new(disk),
        );
        old.let_go();
    }

    /// Settles a claim an adopt left in the files area against `recorded`, the store the record
    /// names there: the claim held since the adopt where the area is still the folder it holds,
    /// and otherwise one read from the area. A files area that is not there has nothing to
    /// settle now: a claim for the store the record names becomes the marker once it is back.
    /// Whether or not the claim settles, a store the record names in place of the one in use is
    /// used from then on, unmounted until a folder holding its marker is back, so the record is
    /// never written back to the store it replaced. It blocks.
    pub fn settle(&self, recorded: Option<String>) -> io::Result<()> {
        let area = self.area();
        let held = self
            .unsettled
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .filter(|claim| claim.held() && claim.waits());
        let settled = match held {
            Some(claim) => self.settle_held(claim, recorded.as_deref()),
            None if self.reachable() => Ok(()),
            None => match self.files().pending(&area) {
                Ok(Some(claim)) => self.settle_held(claim, recorded.as_deref()),
                Ok(None) => Ok(()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error),
            },
        };
        self.follow_record(recorded, area);
        settled
    }

    fn settle_held(&self, claim: disk::Claim, recorded: Option<&str>) -> io::Result<()> {
        let settled = settled(&claim, recorded);
        let kept = match settled.inspect_err(|_| self.hold_unsettled(claim))? {
            Settled::Promoted(disk) => {
                self.swap(disk);
                None
            }
            Settled::Kept(id) => Some(id),
            Settled::Undone | Settled::Unrecorded => None,
        };
        *self.kept.lock().unwrap_or_else(PoisonError::into_inner) = kept;
        Ok(())
    }

    fn follow_record(&self, recorded: Option<String>, area: PathBuf) {
        if let Some(recorded) = recorded
            && recorded != self.files().id()
        {
            self.swap(Disk::unmounted(recorded, area, Place::BackupFiles));
        }
    }

    /// The store id of an adopt's claim the server kept, since the files area takes no locks,
    /// while the files area still holds it. It blocks.
    pub fn kept_claim(&self) -> Option<String> {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let id = kept.clone()?;
        let area = self.area();
        // A files area whose disk went away keeps the claim until it is back.
        if !area.is_dir() {
            return None;
        }
        let held =
            fs::read_to_string(area.join(disk::PENDING)).is_ok_and(|found| found.trim() == id);
        if !held {
            *kept = None;
            return None;
        }
        Some(id)
    }

    fn checked(&self) -> io::Result<()> {
        self.files().reach().map_err(|untaken| {
            untaken.unwrap_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "the backup folder is not there, or does not hold this instance's files",
                )
            })
        })
    }

    fn folder_of(&self, area: Area, instance: &str) -> PathBuf {
        self.root.join(area.name()).join(instance)
    }

    /// The files directly in `instance`'s folder of `area`, by name, with each one's size and
    /// stamp. It blocks.
    pub fn list_in(&self, area: Area, instance: &str) -> io::Result<Vec<(String, u64, String)>> {
        self.checked()?;
        listed(&self.folder_of(area, instance))
    }

    /// Every backup in an instance's folder, as its folder and name, and its size. It blocks.
    pub fn list_all(&self) -> io::Result<Vec<(Vec<String>, u64)>> {
        self.checked()?;
        let entries = match fs::read_dir(self.root.join(BACKUPS)) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut found = Vec::new();
        for entry in entries {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let instance = entry.file_name().to_string_lossy().into_owned();
            for (name, size, _) in listed(&entry.path())? {
                found.push((vec![instance.clone(), name], size));
            }
        }
        Ok(found)
    }

    /// The file `name` in `instance`'s folder of `area`, with its size and stamp as it was
    /// opened, where the folder holds it. It blocks.
    pub fn open_in(
        &self,
        area: Area,
        instance: &str,
        name: &str,
    ) -> io::Result<Option<(u64, String, File)>> {
        self.checked()?;
        match File::open(self.folder_of(area, instance).join(name)) {
            Ok(file) => {
                let meta = file.metadata()?;
                Ok(meta.is_file().then(|| (meta.len(), stamp(&meta), file)))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The copy of `hash` in `instance`'s files area, where there is one. It blocks.
    pub fn open_copy(&self, instance: &str, hash: &Hash) -> io::Result<Option<File>> {
        self.checked()?;
        let hex = hash.hex();
        let path = self
            .root
            .join(FILES)
            .join(instance)
            .join(&hex[0..4])
            .join(hex);
        match File::open(path) {
            Ok(file) => Ok(file.metadata()?.is_file().then_some(file)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The size of the copy of `hash` in `instance`'s files area, where there is one. It blocks.
    pub fn copy_size(&self, instance: &str, hash: &Hash) -> io::Result<Option<u64>> {
        self.open_copy(instance, hash)?
            .map(|file| file.metadata().map(|meta| meta.len()))
            .transpose()
    }

    /// Deletes `name` from this instance's folder of `area`; one not there is already gone. It
    /// blocks.
    pub fn delete(&self, area: Area, name: &str) -> io::Result<()> {
        self.checked()?;
        let _lock = self.writing()?;
        let own = self.folder_of(area, &self.instance);
        match fs::remove_file(own.join(name)) {
            Ok(()) => File::open(&own)?.sync_all(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// Removes what a backup or a copy left half written when its process ended. Only one backup
    /// runs at a time, so every partial file in this instance's folders is a leftover, unless
    /// the files area took no lock and another server may be writing it. It blocks.
    pub fn clear_leftovers(&self) -> io::Result<usize> {
        self.checked()?;
        let _lock = self.writing()?;
        let files = self.files();
        let mut cleared = files.clear_tmp_before(self.started)?;
        if files.unlocked().is_some() {
            return Ok(cleared);
        }
        for area in [Area::Backups, Area::Parts] {
            cleared += clear_partials(&self.folder_of(area, &self.instance))?;
        }
        Ok(cleared)
    }

    /// A temporary file beside `name` in this instance's folder of `area`, made with the folders
    /// above it inside the named folder. It blocks.
    fn partial(&self, area: Area, name: &str) -> io::Result<Partial> {
        self.checked()?;
        let lock = self.writing()?;
        let above = self.root.join(area.name());
        make_inside(&above)?;
        let own = above.join(&self.instance);
        make_inside(&own)?;
        let path = own.join(format!(".{name}.{}{PARTIAL}", Uuid::now_v7()));
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        Ok(Partial {
            target: own.join(name),
            folder: own,
            path,
            file: Some(file),
            placed: false,
            lock,
            area: self.area(),
        })
    }
}

/// Removes the partial files in `own`. It blocks.
fn clear_partials(own: &Path) -> io::Result<usize> {
    let entries = match fs::read_dir(own) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    let mut cleared = 0;
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') && name.ends_with(PARTIAL) {
            match fs::remove_file(entry.path()) {
                Ok(()) => cleared += 1,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
    }
    if cleared > 0 {
        File::open(own)?.sync_all()?;
    }
    Ok(cleared)
}

/// Makes one folder whose parent must exist; one already there is kept.
fn make_inside(path: &Path) -> io::Result<()> {
    match fs::create_dir(path) {
        Ok(()) => {
            if let Some(parent) = path.parent() {
                File::open(parent)?.sync_all()?;
            }
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists && path.is_dir() => Ok(()),
        Err(error) => Err(error),
    }
}

/// A file's size, modified time, inode and, where the file system records one, birth time. A
/// disk's decay, or a write in place that sets the time back, keeps it. The change time is left
/// out, since a rename changes it on some file systems.
pub fn stamp(meta: &Metadata) -> String {
    let mut stamp = format!(
        "{}-{}.{:09}-{}",
        meta.len(),
        meta.mtime(),
        meta.mtime_nsec(),
        meta.ino()
    );
    if let Some(born) = meta
        .created()
        .ok()
        .and_then(|at| at.duration_since(SystemTime::UNIX_EPOCH).ok())
    {
        stamp.push_str(&format!("-{}.{:09}", born.as_secs(), born.subsec_nanos()));
    }
    stamp
}

/// Files directly in `folder` whose names a listing may read, by name, size and stamp.
fn listed(folder: &Path) -> io::Result<Vec<(String, u64, String)>> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        match entry.metadata() {
            Ok(meta) if meta.is_file() => found.push((name, meta.len(), stamp(&meta))),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(found)
}

/// A file of a backup being written; it goes when this does, unless it was given its name.
struct Partial {
    target: PathBuf,
    folder: PathBuf,
    path: PathBuf,
    file: Option<File>,
    placed: bool,
    lock: Lock,
    /// The files area `lock` was taken on.
    area: PathBuf,
}

impl Partial {
    fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        match self.file.as_mut() {
            Some(file) => file.write_all(bytes),
            None => Err(io::Error::other("a partial backup was closed")),
        }
    }

    /// Syncs the bytes, gives them the backup's name and syncs the folder that names them.
    /// Answers the file's stamp under its name.
    fn place(&mut self) -> io::Result<String> {
        let Some(file) = self.file.take() else {
            return Err(io::Error::other("a partial backup was closed"));
        };
        file.sync_all()?;
        self.lock.kept(&self.area)?;
        fs::rename(&self.path, &self.target)?;
        self.placed = true;
        let stamped = stamp(&file.metadata()?);
        drop(file);
        File::open(&self.folder)?.sync_all()?;
        Ok(stamped)
    }
}

impl Drop for Partial {
    fn drop(&mut self) {
        if !self.placed {
            self.file.take();
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// A file of a backup written whole under a temporary name, which no listing reads until it is
/// placed.
pub struct Written {
    partial: Partial,
    pub size: u64,
}

impl Written {
    /// Gives the file its name, so it is listed whole or not at all. Answers its size and stamp.
    pub async fn place(self) -> io::Result<(u64, String)> {
        let Written { mut partial, size } = self;
        let stamped = tokio::task::spawn_blocking(move || partial.place())
            .await
            .map_err(io::Error::other)??;
        Ok((size, stamped))
    }
}

/// Writes a file of a backup to a temporary name in this instance's folder of `area`.
pub async fn write(
    folder: Arc<Folder>,
    area: Area,
    name: String,
    mut bytes: ByteStream,
    faults: Arc<Faults>,
) -> io::Result<Written> {
    let mut partial = tokio::task::spawn_blocking(move || folder.partial(area, &name))
        .await
        .map_err(io::Error::other)??;
    let mut size = 0u64;
    let mut first = true;
    while let Some(chunk) = bytes.next().await {
        let chunk = chunk?;
        size += chunk.len() as u64;
        partial = tokio::task::spawn_blocking(move || partial.append(&chunk).map(|()| partial))
            .await
            .map_err(io::Error::other)??;
        if std::mem::take(&mut first) && faults.fail(FAIL_BACKUP_FOLDER_WRITE, None) {
            return Err(full());
        }
    }
    Ok(Written { partial, size })
}

fn full() -> io::Error {
    io::Error::new(io::ErrorKind::StorageFull, "No space left on device")
}

/// `bytes` that fail as a full disk would after their first chunk, where the fault says so.
pub fn filling(bytes: ByteStream, faults: Arc<Faults>) -> ByteStream {
    let mut first = true;
    bytes
        .flat_map(move |chunk| {
            let fails = chunk.is_ok()
                && std::mem::take(&mut first)
                && faults.fail(FAIL_BACKUP_FOLDER_WRITE, None);
            let after = fails.then(|| Err(full()));
            stream::iter(std::iter::once(chunk).chain(after))
        })
        .boxed()
}

/// A folder at `root` whose files area went unmounted, as `open` takes it.
#[cfg(test)]
pub(crate) fn unmounted_at(root: &Path) -> Arc<Folder> {
    let area = root.join(FILES).join("instance");
    Arc::new(Folder {
        root: root.to_path_buf(),
        instance: "instance".into(),
        files: RwLock::new(Arc::new(Disk::unmounted(
            "old".into(),
            area.clone(),
            Place::BackupFiles,
        ))),
        claim_key: resolved(&area),
        kept: Mutex::new(None),
        unsettled: Mutex::new(None),
        started: SystemTime::now(),
        writing: Mutex::default(),
    })
}

/// A folder at `root` the record names as the store `recorded`, whose files area holds an
/// adopt's claim for `pending`.
#[cfg(test)]
pub(crate) fn claimed_for(root: &Path, recorded: &str, pending: &str) -> Arc<Folder> {
    let folder = unmounted_at(root);
    let area = root.join(FILES).join("instance");
    fs::create_dir_all(&area).unwrap();
    fs::write(area.join(disk::PENDING), pending).unwrap();
    folder.swap(Disk::unmounted(recorded.into(), area, Place::BackupFiles));
    folder
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;

    use super::*;
    use tempfile::TempDir;

    fn opened(root: &Path) -> Folder {
        let area = root.join(FILES).join("instance");
        fs::create_dir_all(&area).unwrap();
        Folder {
            root: root.to_path_buf(),
            instance: "instance".into(),
            files: RwLock::new(Arc::new(
                Disk::open(&area, Place::BackupFiles, None).unwrap(),
            )),
            claim_key: resolved(&area),
            kept: Mutex::new(None),
            unsettled: Mutex::new(None),
            started: SystemTime::now(),
            writing: Mutex::default(),
        }
    }

    #[test]
    fn a_backup_writes_nothing_more_once_another_folder_is_at_its_files_areas_path() {
        let root = TempDir::new().unwrap();
        let folder = opened(root.path());
        let _lock = folder.hold().unwrap();
        // The witness that each is taken while the folder held is the one at the path.
        folder.delete(Area::Parts, "none").unwrap();
        folder.clear_leftovers().unwrap();
        let mut begun = folder.partial(Area::Parts, "begun").unwrap();

        let (area, away) = (folder.area(), root.path().join("away"));
        fs::rename(&area, &away).unwrap();
        fs::create_dir(&area).unwrap();
        fs::copy(away.join(disk::MARKER), area.join(disk::MARKER)).unwrap();

        assert!(folder.partial(Area::Parts, "next").is_err(), "wrote");
        assert!(folder.delete(Area::Parts, "none").is_err(), "deleted");
        assert!(folder.clear_leftovers().is_err(), "cleared");
        assert!(begun.place().is_err(), "placed");
    }

    #[test]
    fn a_backup_runs_in_a_folder_the_store_held_when_an_adopt_of_it_changed_the_store() {
        let root = TempDir::new().unwrap();
        let folder = opened(root.path());
        fs::remove_file(folder.area().join(disk::MARKER)).unwrap();
        let claim = folder.claim(&Uuid::now_v7().to_string()).unwrap();
        folder.promote(claim, |_| ()).0.unwrap();

        let _lock = folder.hold().unwrap();
        let mut begun = folder.partial(Area::Parts, "begun").unwrap();
        begun.append(b"x").unwrap();
        begun.place().unwrap();
        assert!(folder.reachable());
    }

    #[test]
    fn a_folder_named_again_after_an_adopt_of_the_folder_the_store_held_is_shared_under_the_new_store()
     {
        let root = TempDir::new().unwrap();
        let folder = opened(root.path());
        fs::remove_file(folder.area().join(disk::MARKER)).unwrap();
        let claim = folder.claim(&Uuid::now_v7().to_string()).unwrap();
        folder.promote(claim, |_| ()).0.unwrap();
        let backup = folder.hold().unwrap();
        let lent = Lent::default();
        lent.keep(folder.let_go());

        let shared = Disk::shared_from(&folder.area(), &lent).unwrap();
        assert!(shared.unwritable().is_none());
        assert!(Arc::ptr_eq(&backup, &shared.hold().unwrap()));
    }

    #[test]
    fn a_folder_named_again_is_shared_while_work_begun_before_its_adopt_and_work_of_the_new_store_run()
     {
        let root = TempDir::new().unwrap();
        let folder = opened(root.path());
        let old_work = folder.files().hold().unwrap();
        fs::remove_file(folder.area().join(disk::MARKER)).unwrap();
        let claim = folder.claim(&Uuid::now_v7().to_string()).unwrap();
        folder.promote(claim, |_| ()).0.unwrap();
        let new_work = folder.files().hold().unwrap();
        let lent = Lent::default();
        lent.keep(folder.let_go());
        assert!(Disk::shared_from(&folder.area(), &lent).is_some());
        drop((old_work, new_work));
    }

    #[test]
    fn a_folder_named_again_is_shared_while_only_work_begun_before_its_adopt_runs() {
        let root = TempDir::new().unwrap();
        let folder = opened(root.path());
        let old_work = folder.files().hold().unwrap();
        fs::remove_file(folder.area().join(disk::MARKER)).unwrap();
        let claim = folder.claim(&Uuid::now_v7().to_string()).unwrap();
        folder.promote(claim, |_| ()).0.unwrap();
        let lent = Lent::default();
        lent.keep(folder.let_go());
        assert!(Disk::shared_from(&folder.area(), &lent).is_some());
        drop(old_work);
    }

    #[test]
    fn a_follow_to_the_store_the_record_names_keeps_waiting_for_the_work_that_held_the_folder() {
        let parent = TempDir::new().unwrap();
        let root = parent.path().join("disk");
        fs::create_dir(&root).unwrap();
        let folder = opened(&root);
        let backup = folder.hold().unwrap();
        let away = parent.path().join("away");
        fs::rename(&root, &away).unwrap();
        folder_lock::as_removed(|| assert!(folder.files().unwritable().is_some()));
        let recorded = Uuid::now_v7().to_string();
        folder.settle(Some(recorded.clone())).unwrap();
        assert_eq!(folder.files().id(), recorded);

        // The folder is back with the claim for the store the record names.
        fs::rename(&away, &root).unwrap();
        fs::remove_file(folder.area().join(disk::MARKER)).unwrap();
        fs::write(folder.area().join(disk::PENDING), &recorded).unwrap();
        let said = folder.files().unwritable().unwrap();
        assert!(said.waits, "{}", said.why);
        assert!(!said.why.contains("another Marfa server"), "{}", said.why);

        drop(backup);
        assert!(folder.files().unwritable().is_none());
        assert!(folder.reachable());
    }

    #[test]
    fn a_backup_places_no_part_or_manifest_once_another_stores_marker_is_in_the_folder() {
        let root = TempDir::new().unwrap();
        let folder = opened(root.path());
        let _lock = folder.hold().unwrap();
        let mut begun = folder.partial(Area::Parts, "begun").unwrap();
        begun.append(b"bytes").unwrap();
        let marker = folder.area().join(disk::MARKER);
        let own = fs::read_to_string(&marker).unwrap();
        fs::write(&marker, Uuid::now_v7().to_string()).unwrap();

        let refused = begun.place().unwrap_err().to_string();
        assert!(refused.contains("this store's marker"), "{refused}");
        assert!(
            !folder
                .folder_of(Area::Parts, "instance")
                .join("begun")
                .exists()
        );

        // The witness: with its own marker back, the same part is placed.
        fs::write(&marker, own).unwrap();
        let mut again = folder.partial(Area::Parts, "again").unwrap();
        again.append(b"bytes").unwrap();
        again.place().unwrap();
        assert!(
            folder
                .folder_of(Area::Parts, "instance")
                .join("again")
                .exists()
        );
    }

    #[test]
    fn a_backup_writes_nothing_more_once_its_lock_is_lost() {
        folder_lock::on_a_network_share(|| {
            let root = TempDir::new().unwrap();
            let folder = opened(root.path());
            let _lock = folder.hold().unwrap();
            folder.delete(Area::Parts, "none").unwrap();
            fs::remove_file(folder.area().join(folder_lock::LOCK)).unwrap();
            assert!(folder.partial(Area::Parts, "next").is_err(), "wrote");
            assert!(folder.delete(Area::Parts, "none").is_err(), "deleted");
        });
    }

    fn chunks(parts: &[&'static [u8]]) -> ByteStream {
        let parts: Vec<io::Result<Bytes>> = parts
            .iter()
            .map(|part| Ok(Bytes::from_static(part)))
            .collect();
        stream::iter(parts).boxed()
    }

    #[tokio::test]
    async fn a_folder_let_go_stays_locked_until_its_backup_and_its_last_write_end() {
        let dir = TempDir::new().unwrap();
        let folder = Arc::new(opened(dir.path()));
        let area = folder.area();
        let write = |name: &str| {
            write(
                folder.clone(),
                Area::Parts,
                name.into(),
                chunks(&[b"bytes"]),
                Arc::new(Faults::default()),
            )
        };
        let backup = folder.hold().unwrap();
        folder.let_go();
        // A write its caller stopped waiting for may still be going after the backup ends.
        let unplaced = write("a").await.unwrap();
        assert!(crate::app::blobs::lock_blobs(&area).is_err());
        drop(backup);
        assert!(crate::app::blobs::lock_blobs(&area).is_err());
        drop(unplaced);
        assert!(crate::app::blobs::lock_blobs(&area).is_ok());
        assert!(write("b").await.is_err());
        assert!(folder.delete(Area::Parts, "a").is_err());
    }

    #[tokio::test]
    async fn a_backup_is_listed_only_once_it_is_whole() {
        let dir = TempDir::new().unwrap();
        let folder = Arc::new(opened(dir.path()));
        let faults = Arc::new(Faults::default());
        let written = write(
            folder.clone(),
            Area::Backups,
            "a.json".into(),
            chunks(&[b"one", b"two"]),
            faults.clone(),
        )
        .await
        .unwrap();
        assert!(
            folder
                .list_in(Area::Backups, "instance")
                .unwrap()
                .is_empty()
        );
        let (size, placed) = written.place().await.unwrap();
        assert_eq!(size, 6);
        assert_eq!(
            folder.list_in(Area::Backups, "instance").unwrap(),
            [("a.json".into(), 6, placed.clone())]
        );
        let (_, opened, _) = folder
            .open_in(Area::Backups, "instance", "a.json")
            .unwrap()
            .unwrap();
        assert_eq!(opened, placed);
        let path = dir.path().join(BACKUPS).join("instance").join("a.json");
        fs::write(&path, b"onetwo").unwrap();
        let (_, _, rewritten) = folder.list_in(Area::Backups, "instance").unwrap().remove(0);
        assert_ne!(rewritten, placed);
        let dropped = write(
            folder.clone(),
            Area::Backups,
            "c.json".into(),
            chunks(&[b"never placed"]),
            faults.clone(),
        )
        .await
        .unwrap();
        drop(dropped);

        let broken = stream::iter([
            Ok(Bytes::from_static(b"half")),
            Err(io::Error::other("the archive stopped")),
        ])
        .boxed();
        assert!(
            write(
                folder.clone(),
                Area::Backups,
                "b.json".into(),
                broken,
                faults
            )
            .await
            .is_err()
        );
        let own = dir.path().join(BACKUPS).join("instance");
        let mut names: Vec<String> = fs::read_dir(&own)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["a.json"]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_file_given_another_birth_time_with_its_size_time_and_inode_kept_is_stamped_anew() {
        use std::os::darwin::fs::FileTimesExt as _;

        let dir = TempDir::new().unwrap();
        let path = dir.path().join("p.ndjson.gz");
        fs::write(&path, b"part").unwrap();
        let before = fs::metadata(&path).unwrap();
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(
                fs::FileTimes::new()
                    .set_modified(before.modified().unwrap())
                    .set_created(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(86_400)),
            )
            .unwrap();
        let after = fs::metadata(&path).unwrap();
        assert_eq!(
            (after.len(), after.modified().unwrap(), after.ino()),
            (before.len(), before.modified().unwrap(), before.ino())
        );
        assert_ne!(after.created().unwrap(), before.created().unwrap());
        assert_ne!(stamp(&after), stamp(&before));
    }

    #[test]
    fn leftovers_are_cleared_and_never_listed() {
        let dir = TempDir::new().unwrap();
        let folder = opened(dir.path());
        let own = dir.path().join(BACKUPS).join("instance");
        let parts = dir.path().join(PARTS).join("instance");
        fs::create_dir_all(&own).unwrap();
        fs::create_dir_all(&parts).unwrap();
        fs::write(own.join(".x.json.0190.partial"), b"half").unwrap();
        fs::write(own.join("kept.json"), b"whole").unwrap();
        fs::write(parts.join(".p.ndjson.gz.0190.partial"), b"half").unwrap();
        fs::write(parts.join("p.ndjson.gz"), b"part").unwrap();
        let sized = |area| -> Vec<(String, u64)> {
            folder
                .list_in(area, "instance")
                .unwrap()
                .into_iter()
                .map(|(name, size, _)| (name, size))
                .collect()
        };
        assert_eq!(sized(Area::Backups), [("kept.json".into(), 5)]);
        assert_eq!(sized(Area::Parts), [("p.ndjson.gz".into(), 4)]);
        assert_eq!(folder.clear_leftovers().unwrap(), 2);
        assert!(own.join("kept.json").exists());
        assert!(parts.join("p.ndjson.gz").exists());
        assert!(!own.join(".x.json.0190.partial").exists());
        assert!(!parts.join(".p.ndjson.gz.0190.partial").exists());
    }

    #[test]
    fn an_area_without_locks_clears_no_leftover_it_did_not_make() {
        let dir = TempDir::new().unwrap();
        let folder = crate::server_lock::without_locks(|| opened(dir.path()));
        assert!(folder.files().unlocked().is_some());
        let own = dir.path().join(BACKUPS).join("instance");
        fs::create_dir_all(&own).unwrap();
        let partial = own.join(".x.json.0190.partial");
        fs::write(&partial, b"half").unwrap();
        let half = dir
            .path()
            .join(FILES)
            .join("instance")
            .join("tmp")
            .join("half");
        fs::write(&half, b"half").unwrap();
        assert_eq!(folder.clear_leftovers().unwrap(), 0);
        assert!(partial.exists());
        assert!(half.exists());
    }

    #[test]
    fn a_folder_that_went_away_answers_nothing_and_nothing_is_made() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("disk");
        fs::create_dir(&root).unwrap();
        let folder = opened(&root);
        fs::remove_dir_all(&root).unwrap();
        assert!(folder.list_in(Area::Backups, "instance").is_err());
        assert!(folder.partial(Area::Backups, "a.json").is_err());
        assert!(folder.partial(Area::Parts, "p.ndjson.gz").is_err());
        assert!(folder.clear_leftovers().is_err());
        assert!(!root.exists());
        fs::create_dir(&root).unwrap();
        assert!(folder.partial(Area::Parts, "p.ndjson.gz").is_err());
        assert!(fs::read_dir(&root).unwrap().next().is_none());
    }

    #[test]
    fn a_folder_inside_the_data_directory_is_refused_however_it_is_written() {
        let dir = TempDir::new().unwrap();
        let data = dir.path().join("data");
        fs::create_dir(&data).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&data, &link).unwrap();
        for inside in [
            data.clone(),
            data.join("backups"),
            link.join("later/backups"),
        ] {
            assert!(
                outside(&inside, &[("data directory", &data)]).is_err(),
                "{inside:?}"
            );
        }
        assert!(outside(&dir.path().join("elsewhere"), &[("data directory", &data)]).is_ok());
        assert!(outside(&dir.path().join("data2"), &[("data directory", &data)]).is_ok());
    }

    /// Makes `root`'s files area with a FIFO as its marker, so a claim there waits for a writer.
    fn stalling(root: &Path) -> PathBuf {
        let area = root.join(FILES).join("instance");
        fs::create_dir_all(&area).unwrap();
        let marker = area.join(disk::MARKER);
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&marker)
                .status()
                .unwrap()
                .success()
        );
        marker
    }

    /// Lets the claim waiting on `marker` go on, having written `sent` to it.
    async fn release(marker: &Path, sent: &[u8]) {
        use std::os::unix::fs::OpenOptionsExt as _;
        let mut writer = None;
        for _ in 0..500 {
            // Opening a FIFO's write end without blocking fails until a reader holds it.
            writer = OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(marker)
                .ok();
            if writer.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let _ = fs::remove_file(marker);
        if let Some(writer) = writer.as_mut() {
            writer.write_all(sent).unwrap();
        }
    }

    async fn until_ended(folders: &[&Arc<Folder>]) {
        for _ in 0..500 {
            if folders.iter().all(|folder| !folder.claim_unended()) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn work_on_the_files_area_frees_it_by_the_time_it_answers() {
        let dir = TempDir::new().unwrap();
        let folder = unmounted_at(dir.path());
        for _ in 0..100_000 {
            let answered = folder
                .within(Duration::from_secs(15), |_| Ok(()), |()| {})
                .await;
            assert!(matches!(answered, Ok(Ok(()))), "{answered:?}");
            assert!(
                !folder.claim_unended(),
                "the files area was still held once its work answered"
            );
        }
    }

    /// Claims `folder`'s files area for `id` as an adopt does, undoing a claim given up on.
    async fn claim_within(
        folder: &Arc<Folder>,
        id: &str,
        deadline: Duration,
    ) -> Option<io::Result<disk::Claim>> {
        let id = id.to_string();
        folder
            .within(
                deadline,
                move |folder| folder.claim(&id),
                |claim| {
                    let _ = claim.undo();
                },
            )
            .await
            .ok()
    }

    /// A claim on a folder at `root` is given up on; a folder at `other` then tries to claim.
    async fn claimed_beside(root: &Path, other: &Path) -> (bool, bool, Arc<Folder>) {
        let marker = stalling(root);
        let pending = root.join(FILES).join("instance").join(disk::PENDING);
        let (given_up, again) = (unmounted_at(root), unmounted_at(other));
        let late = claim_within(&given_up, "late", Duration::from_millis(50)).await;
        assert!(late.is_none(), "the claim did not wait on the marker");
        let held = again.claim_unended();
        let refused = claim_within(&again, "other", Duration::from_millis(50))
            .await
            .is_none();
        // Release the stalled claim before assertions so a failing test can end.
        release(&marker, &[]).await;
        until_ended(&[&given_up, &again]).await;
        assert!(!given_up.claim_unended());
        assert!(!pending.exists(), "the claim given up on was not undone");
        assert!(!marker.exists());
        assert_eq!(given_up.files().id(), "old");
        (held, refused, again)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_claim_given_up_on_keeps_any_folder_at_its_area_from_claiming_until_it_ends() {
        let dir = TempDir::new().unwrap();
        // A folder opened again at the same root, as a switch away and back opens one.
        let (held, refused, again) = claimed_beside(dir.path(), dir.path()).await;
        assert!(
            held,
            "a folder at the same area could claim while the first claim ran"
        );
        assert!(refused);
        assert_eq!(again.files().id(), "old");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_claim_given_up_on_keeps_a_folder_named_through_a_link_from_claiming() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("disk");
        fs::create_dir(&root).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&root, &link).unwrap();
        let (held, refused, again) = claimed_beside(&root, &link).await;
        assert!(
            held,
            "a folder named through a link could claim while the first claim ran"
        );
        assert!(refused);
        assert_eq!(again.files().id(), "old");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_claim_given_up_on_that_then_fails_ends_its_claim_and_changes_nothing() {
        let dir = TempDir::new().unwrap();
        let marker = stalling(dir.path());
        let pending = dir.path().join(FILES).join("instance").join(disk::PENDING);
        let folder = unmounted_at(dir.path());
        let late = claim_within(&folder, "recorded", Duration::from_millis(50)).await;
        let held = folder.claim_unended();
        // A marker that is not text fails the claim.
        release(&marker, &[0xff]).await;
        until_ended(&[&folder]).await;

        assert!(late.is_none());
        assert!(held);
        assert!(!folder.claim_unended());
        assert_eq!(folder.files().id(), "old");
        assert!(!folder.reachable());
        assert!(!pending.exists());
        let claim = claim_within(&folder, "retry", Duration::from_secs(2))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(claim.id(), "retry");
        assert_eq!(fs::read_to_string(&pending).unwrap(), "retry");
    }

    #[test]
    fn a_claim_the_record_names_is_promoted_and_one_it_does_not_is_undone() {
        let (recorded, other) = (Uuid::now_v7().to_string(), Uuid::now_v7().to_string());
        let dir = TempDir::new().unwrap();
        let folder = claimed_for(dir.path(), &recorded, &recorded);
        folder.settle(Some(recorded.clone())).unwrap();
        assert!(folder.reachable());
        assert_eq!(folder.files().id(), recorded);
        let area = dir.path().join(FILES).join("instance");
        assert_eq!(
            fs::read_to_string(area.join(disk::MARKER)).unwrap(),
            recorded
        );
        assert!(!area.join(disk::PENDING).exists());

        let dir = TempDir::new().unwrap();
        let folder = claimed_for(dir.path(), &recorded, &other);
        folder.settle(Some(recorded.clone())).unwrap();
        let area = dir.path().join(FILES).join("instance");
        assert!(!folder.reachable());
        assert!(!area.join(disk::PENDING).exists());
        assert!(!area.join(disk::MARKER).exists());

        // With no record, a claim is kept for the owner to see.
        let dir = TempDir::new().unwrap();
        let folder = claimed_for(dir.path(), &recorded, &other);
        folder.settle(None).unwrap();
        let area = dir.path().join(FILES).join("instance");
        assert!(area.join(disk::PENDING).exists());
    }

    #[test]
    fn a_claim_for_another_store_in_an_area_without_locks_is_kept_at_start_and_on_a_follow() {
        let recorded = Uuid::now_v7().to_string();
        for code in [libc::ENOTSUP, libc::EOPNOTSUPP, libc::ENOLCK] {
            let other = Uuid::now_v7().to_string();
            let dir = TempDir::new().unwrap();
            let area = dir.path().join(FILES).join("instance");
            fs::create_dir_all(&area).unwrap();
            fs::write(area.join(disk::PENDING), &other).unwrap();
            let opened = crate::server_lock::without_locks_answering(code, || {
                settled_at_start(&area, &recorded)
            });
            assert_eq!(opened.1.as_deref(), Some(other.as_str()), "{code}");
            assert!(opened.0.is_none(), "{code}");
            assert_eq!(
                fs::read_to_string(area.join(disk::PENDING)).unwrap(),
                other,
                "{code}: a claim was removed at start without a lock"
            );

            let dir = TempDir::new().unwrap();
            let folder = claimed_for(dir.path(), &recorded, &other);
            let area = dir.path().join(FILES).join("instance");
            crate::server_lock::without_locks_answering(code, || {
                folder.settle(Some(recorded.clone()))
            })
            .unwrap();
            assert_eq!(
                fs::read_to_string(area.join(disk::PENDING)).unwrap(),
                other,
                "{code}: a claim was removed on a follow without a lock"
            );
            assert!(!folder.reachable(), "{code}");
            assert_eq!(
                folder.kept_claim().as_deref(),
                Some(other.as_str()),
                "{code}"
            );
            fs::remove_file(area.join(disk::PENDING)).unwrap();
            assert!(folder.kept_claim().is_none(), "{code}");
        }
    }

    #[test]
    fn an_adopts_own_claim_given_up_in_an_area_without_locks_is_kept_and_blocks_another_adopt() {
        // The witness: a locked area removes the claim given up and keeps nothing.
        let dir = TempDir::new().unwrap();
        let folder = unmounted_at(dir.path());
        let pending = dir.path().join(FILES).join("instance").join(disk::PENDING);
        let claim = folder.claim(&Uuid::now_v7().to_string()).unwrap();
        assert!(!folder.give_up(&claim).unwrap());
        assert!(!pending.exists());
        assert!(folder.kept_claim().is_none());
        // A claim left pending in a locked area is one a new claim takes over.
        fs::write(&pending, Uuid::now_v7().to_string()).unwrap();
        assert_eq!(folder.adoptable().unwrap(), Adoptable::Unmarked);
        fs::remove_file(&pending).unwrap();

        for code in [libc::ENOTSUP, libc::EOPNOTSUPP, libc::ENOLCK] {
            let dir = TempDir::new().unwrap();
            let folder = unmounted_at(dir.path());
            let pending = dir.path().join(FILES).join("instance").join(disk::PENDING);
            let id = Uuid::now_v7().to_string();
            let kept = crate::server_lock::without_locks_answering(code, || {
                let claim = folder.claim(&id)?;
                folder.give_up(&claim)
            })
            .unwrap();
            assert!(kept, "{code}");
            assert_eq!(fs::read_to_string(&pending).unwrap(), id, "{code}");
            assert_eq!(folder.kept_claim().as_deref(), Some(id.as_str()), "{code}");
            let looked =
                crate::server_lock::without_locks_answering(code, || folder.adoptable()).unwrap();
            assert_eq!(looked, Adoptable::Claimed(id.clone()), "{code}");

            let refused = crate::server_lock::without_locks_answering(code, || {
                folder.claim(&Uuid::now_v7().to_string())
            })
            .unwrap_err();
            assert_eq!(refused.kind(), io::ErrorKind::AlreadyExists, "{code}");
            assert!(
                refused.to_string().contains(&pending.display().to_string()),
                "{code}: {refused}"
            );
            assert_eq!(fs::read_to_string(&pending).unwrap(), id, "{code}");
        }
    }

    #[test]
    fn a_claim_the_record_names_is_settled_when_the_folder_opens_again() {
        let recorded = Uuid::now_v7().to_string();
        let dir = TempDir::new().unwrap();
        let area = dir.path().join(FILES).join("instance");
        fs::create_dir_all(&area).unwrap();
        fs::write(area.join(disk::PENDING), &recorded).unwrap();
        let promoted = settled_at_start(&area, &recorded).0.unwrap();
        assert_eq!(promoted.id(), recorded);
        assert_eq!(
            fs::read_to_string(area.join(disk::MARKER)).unwrap(),
            recorded
        );

        let dir = TempDir::new().unwrap();
        let area = dir.path().join(FILES).join("instance");
        fs::create_dir_all(&area).unwrap();
        fs::write(area.join(disk::PENDING), Uuid::now_v7().to_string()).unwrap();
        assert!(settled_at_start(&area, &recorded).0.is_none());
        assert!(!area.join(disk::PENDING).exists());
        assert!(!area.join(disk::MARKER).exists());
    }

    #[test]
    fn a_fingerprint_ignores_what_the_system_and_the_server_make() {
        let dir = TempDir::new().unwrap();
        let folder = unmounted_at(dir.path());
        let before = folder.fingerprint().unwrap();
        let area = dir.path().join(FILES).join("instance");
        fs::create_dir_all(area.join(disk::TMP)).unwrap();
        for made in [
            dir.path().join(".DS_Store"),
            dir.path().join("._backups"),
            dir.path().join(FILES).join(".DS_Store"),
            area.join(".DS_Store"),
            area.join(disk::MARKER),
            area.join(disk::PENDING),
            area.join(folder_lock::LOCK),
        ] {
            fs::write(made, b"x").unwrap();
        }
        assert_eq!(folder.fingerprint().unwrap(), before);

        fs::write(area.join("abcd"), b"x").unwrap();
        assert_ne!(folder.fingerprint().unwrap(), before, "a file in the area");
    }

    #[test]
    fn a_fingerprint_tells_a_folder_swapped_at_the_same_path() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("backups");
        fs::create_dir_all(root.join("backups")).unwrap();
        let folder = unmounted_at(&root);
        let before = folder.fingerprint().unwrap();
        assert_eq!(folder.fingerprint().unwrap(), before);

        fs::rename(&root, dir.path().join("moved")).unwrap();
        fs::create_dir_all(root.join("backups")).unwrap();
        assert_ne!(folder.fingerprint().unwrap(), before);
    }

    #[test]
    fn an_adopts_claim_and_its_marker_leave_the_fingerprint_as_it_was() {
        let dir = TempDir::new().unwrap();
        let folder = unmounted_at(dir.path());
        let before = folder.fingerprint().unwrap();
        let claim = folder.claim("adopted").unwrap();
        assert_eq!(folder.fingerprint().unwrap(), before, "the claim");
        let (written, after) = folder.promote(claim, |folder| {
            (
                folder.files().id().to_string(),
                folder.fingerprint().unwrap(),
            )
        });
        written.unwrap();
        assert_eq!(after.0, "old", "read before the new store is in use");
        assert_eq!(after.1, before, "the marker");
        assert_eq!(folder.files().id(), "adopted");
    }

    #[test]
    fn a_fingerprint_binds_the_files_folder_and_the_area_unless_missing_or_empty() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("backups");
        fs::create_dir_all(&root).unwrap();
        let folder = unmounted_at(&root);
        let files = root.join(FILES);
        let before = folder.fingerprint().unwrap();
        fs::create_dir_all(files.join("instance")).unwrap();
        assert_eq!(folder.fingerprint().unwrap(), before, "empty folders");

        // Another files folder holding the same area, in place of the one read.
        fs::write(files.join("instance").join("abcd"), b"x").unwrap();
        let held = folder.fingerprint().unwrap();
        assert_ne!(held, before, "a file in the area");
        assert_eq!(folder.fingerprint().unwrap(), held);
        let other = dir.path().join("other files");
        fs::create_dir_all(&other).unwrap();
        fs::rename(files.join("instance"), other.join("instance")).unwrap();
        fs::remove_dir(&files).unwrap();
        fs::rename(&other, &files).unwrap();
        assert_ne!(
            folder.fingerprint().unwrap(),
            held,
            "a files folder swapped"
        );

        // A link to a folder elsewhere, which may be another volume.
        fs::remove_dir_all(&files).unwrap();
        let elsewhere = dir.path().join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &files).unwrap();
        assert_ne!(
            folder.fingerprint().unwrap(),
            before,
            "a linked files folder"
        );
        fs::remove_file(&files).unwrap();
        fs::create_dir_all(&files).unwrap();
        std::os::unix::fs::symlink(&elsewhere, files.join("instance")).unwrap();
        assert_ne!(folder.fingerprint().unwrap(), before, "a linked area");
    }
}
