use super::writers::{Census, Writers};
use crate::directory::{Directory, Metadata, Mode, OFlags};
use serde::{Deserialize, Serialize};
use std::fs::File;
#[cfg(test)]
use std::io::Write;
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

mod hooks;
pub(crate) use hooks::*;

#[derive(Debug)]
pub(crate) enum Unlanded {
    Failed(io::Error),
    Changed,
    Busy,
}

impl std::fmt::Display for Unlanded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unlanded::Failed(error) => error.fmt(f),
            Unlanded::Changed => f.write_str("it changed on the disk while it was being written"),
            Unlanded::Busy => f.write_str(BUSY),
        }
    }
}

impl From<Unlanded> for io::Error {
    fn from(unlanded: Unlanded) -> io::Error {
        match unlanded {
            Unlanded::Failed(error) => error,
            Unlanded::Changed => io::Error::other(Unlanded::Changed.to_string()),
            Unlanded::Busy => busy(),
        }
    }
}

const BUSY: &str =
    "a program has it open for writing, so Marfa leaves it until that program closes it";

pub(crate) fn busy() -> io::Error {
    io::Error::new(io::ErrorKind::ResourceBusy, BUSY)
}

pub(crate) fn is_busy(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::ResourceBusy
}

impl From<io::Error> for Unlanded {
    fn from(error: io::Error) -> Unlanded {
        Unlanded::Failed(error)
    }
}

#[cfg(test)]
pub(crate) fn write(
    target: &Path,
    bytes: &[u8],
    still: impl FnOnce(Option<&[u8]>) -> bool,
) -> Result<(), Unlanded> {
    land(target, |file, _| file.write_all(bytes), still)
}

pub(crate) fn land_at(
    dir: &Directory,
    guard: Guard<'_>,
    target: &Path,
    fill: impl FnOnce(&mut File, &Path) -> io::Result<()>,
    still: impl FnOnce(Option<&[u8]>) -> bool,
) -> Result<Metadata, Unlanded> {
    land_flushed(dir, Some(guard), target, fill, still, Flush::Full)
}

pub(crate) fn land_owned_at(
    dir: &Directory,
    target: &Path,
    fill: impl FnOnce(&mut File, &Path) -> io::Result<()>,
) -> Result<Metadata, Unlanded> {
    land_flushed(dir, None, target, fill, |_| true, Flush::Full)
}

// A reader still finds the old file or the new one whole, but a power cut can leave the file old, empty or damaged.
pub(crate) fn land_owned_unflushed_at(
    dir: &Directory,
    target: &Path,
    fill: impl FnOnce(&mut File, &Path) -> io::Result<()>,
) -> Result<Metadata, Unlanded> {
    land_flushed(dir, None, target, fill, |_| true, Flush::Never)
}

pub(crate) fn land_ordered_at(
    dir: &Directory,
    guard: Guard<'_>,
    unflushed: &Unflushed,
    target: &Path,
    fill: impl FnOnce(&mut File, &Path) -> io::Result<()>,
    still: impl FnOnce(Option<&[u8]>) -> bool,
) -> Result<Metadata, Unlanded> {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        land_flushed(
            dir,
            Some(guard),
            target,
            fill,
            still,
            Flush::Ordered(unflushed),
        )
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    {
        let _ = unflushed;
        land_at(dir, guard, target, fill, still)
    }
}

#[derive(Clone, Copy)]
enum Flush<'a> {
    Full,
    #[cfg_attr(not(any(target_os = "macos", target_os = "ios")), allow(dead_code))]
    Ordered(&'a Unflushed),
    Never,
}

#[derive(Default)]
pub(crate) struct Unflushed {
    waiting: AtomicU64,
    flushing: std::sync::Mutex<()>,
}

impl Unflushed {
    #[cfg_attr(not(any(target_os = "macos", target_os = "ios")), allow(dead_code))]
    fn add(&self, count: u64) {
        self.waiting.fetch_add(count, Ordering::SeqCst);
    }

    pub(crate) fn flush(&self, dir: &Directory) -> io::Result<()> {
        let _one = self
            .flushing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let waiting = self.waiting.swap(0, Ordering::SeqCst);
        if waiting == 0 {
            return Ok(());
        }
        count(Counted::Full);
        dir.sync().inspect_err(|_| self.add(waiting))
    }
}

#[cfg(unix)]
fn order_dir(dir: &Directory) -> io::Result<()> {
    order(dir.file()).or_else(|_| {
        count(Counted::Full);
        dir.sync()
    })
}

#[cfg(not(unix))]
fn order_dir(dir: &Directory) -> io::Result<()> {
    count(Counted::Full);
    dir.sync()
}

fn order(file: &File) -> io::Result<()> {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        use std::os::fd::AsRawFd;
        let result = if let Some(errno) = forced_barrier_error() {
            Err(io::Error::from_raw_os_error(errno))
        } else {
            loop {
                // SAFETY: the descriptor is open for as long as `file` is.
                match unsafe { libc::fcntl(file.as_raw_fd(), libc::F_BARRIERFSYNC) } {
                    -1 => {
                        let error = io::Error::last_os_error();
                        if error.kind() != io::ErrorKind::Interrupted {
                            break Err(error);
                        }
                    }
                    _ => break Ok(()),
                }
            }
        };
        match result {
            Ok(()) => {
                count(Counted::Barrier);
                return Ok(());
            }
            Err(error)
                if matches!(
                    error.raw_os_error(),
                    Some(libc::ENOTSUP | libc::EINVAL | libc::ENOTTY)
                ) => {}
            Err(error) => return Err(error),
        }
    }
    count(Counted::Full);
    file.sync_all()
}

#[cfg(test)]
thread_local! {
    #[allow(dead_code)]
    pub(crate) static FORCE_BARRIER_ERROR: std::cell::Cell<Option<i32>> = const { std::cell::Cell::new(None) };
    pub(crate) static COUNTS: std::cell::Cell<(u32, u32)> = const { std::cell::Cell::new((0, 0)) };
}

#[cfg(all(test, any(target_os = "macos", target_os = "ios")))]
fn forced_barrier_error() -> Option<i32> {
    FORCE_BARRIER_ERROR.with(std::cell::Cell::get)
}

#[cfg(all(not(test), any(target_os = "macos", target_os = "ios")))]
fn forced_barrier_error() -> Option<i32> {
    None
}

enum Counted {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    Barrier,
    Full,
}

#[cfg(test)]
fn count(kind: Counted) {
    COUNTS.with(|counts| {
        let (barrier, full) = counts.get();
        counts.set(match kind {
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            Counted::Barrier => (barrier + 1, full),
            Counted::Full => (barrier, full + 1),
        });
    });
}

#[cfg(not(test))]
fn count(_: Counted) {}

fn land_flushed(
    dir: &Directory,
    guard: Option<Guard<'_>>,
    target: &Path,
    fill: impl FnOnce(&mut File, &Path) -> io::Result<()>,
    still: impl FnOnce(Option<&[u8]>) -> bool,
    flush: Flush<'_>,
) -> Result<Metadata, Unlanded> {
    let read = Held::take(dir, target)?;
    if let (Some(read), Some(guard)) = (&read, guard)
        && guard.writers.of(&read.file) == Writers::Open
    {
        return Err(Unlanded::Busy);
    }
    let (mut file, beside) = beside(dir)?;
    let landed = (|| {
        // Refused as a write in place would be, though a rename could replace it.
        if let Some(read) = &read {
            if read.metadata.permissions().readonly() {
                return Err(Unlanded::Failed(io::Error::from(
                    io::ErrorKind::PermissionDenied,
                )));
            }
            file.set_permissions(read.metadata.permissions())?;
            keep_attributes(&read.file, &file);
            keep_creation_date(&read.metadata, &file);
        }
        fill(&mut file, &beside)?;
        refuse_sync(target).map_err(Unlanded::Failed)?;
        match flush {
            Flush::Full => {
                count(Counted::Full);
                file.sync_all()?
            }
            Flush::Ordered(_) => order(&file)?,
            Flush::Never => {}
        }
        // Before the rename: a later path lookup might describe a person's save.
        let written = Metadata::of(&file)?;
        save_meanwhile(dir, target);
        if !still(read.as_ref().map(|read| read.bytes.as_slice())) {
            return Err(Unlanded::Changed);
        }
        save_after_last_look(dir, target);
        write_after_last_look(dir, target);
        crash_if_named(target, "crash-before-rename");
        appear_at(dir, target, "create-before-rename")?;
        match (&read, guard) {
            (None, _) => {
                rename_new_at(dir, &beside, dir, target).map_err(|error| {
                    if error.kind() == io::ErrorKind::AlreadyExists {
                        Unlanded::Changed
                    } else {
                        Unlanded::Failed(error)
                    }
                })?;
            }
            (Some(read), Some(guard)) => replace(dir, guard, target, &beside, &written, read)?,
            (Some(_), None) => dir.rename(&beside, dir, target, false)?,
        }
        Ok(written)
    })();
    drop(file);
    if landed.is_err() {
        let _ = dir.unlink(&beside);
        return landed;
    }
    match flush {
        Flush::Full => {
            count(Counted::Full);
            let _ = dir.sync();
        }
        Flush::Ordered(unflushed) => {
            unflushed.add(1);
            let _ = order_dir(dir);
        }
        Flush::Never => {}
    }
    landed
}

#[derive(Clone, Copy)]
pub(crate) struct Guard<'a> {
    pub(crate) aside: &'a Directory,
    pub(crate) ledger: &'a dyn Ledger,
    pub(crate) beside: bool,
    pub(crate) writers: &'a Census,
}

pub(crate) trait Ledger {
    fn record(&self, displacement: &Displacement) -> io::Result<()>;
    fn clear(&self, displacement: &Displacement);
    fn kept(&self, name: &Path, aside: bool, reason: String);
    fn retain(&self, retained: &Retained) -> io::Result<()>;
    fn discarding(&self, retained: &Retained, private: &Path, mark: Mark<'_>) -> io::Result<()>;
}

pub(crate) enum Mark<'a> {
    Moving,
    Left(&'a str),
    Free,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Displaced {
    Exchange,
    Aside,
    Withdraw,
    // The person's own text, which only they discard. A core that can't read this kind leaves the file.
    Chosen,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Object {
    pub(crate) device: u64,
    pub(crate) inode: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) length: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) modified: Option<(u64, u32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) born: Option<u128>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Displacement {
    pub(crate) id: String,
    pub(crate) kind: Displaced,
    pub(crate) target: String,
    pub(crate) kept: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ours: Option<(String, Object)>,
    pub(crate) read: Object,
}

struct Held {
    file: File,
    metadata: Metadata,
    bytes: Vec<u8>,
}

impl Held {
    fn take(dir: &Directory, target: &Path) -> io::Result<Option<Held>> {
        let mut file = match dir.open_file(target, OFlags::RDONLY, Mode::empty()) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let metadata = Metadata::of(&file)?;
        let mut bytes = Vec::with_capacity(usize::try_from(metadata.len()).unwrap_or(0));
        file.read_to_end(&mut bytes)?;
        Ok(Some(Held {
            file,
            metadata,
            bytes,
        }))
    }

    fn object(&self) -> Object {
        let (device, inode) = identity(&self.metadata);
        Object {
            device,
            inode,
            length: None,
            modified: None,
            hash: Some(crate::folder::state::hash(&self.bytes)),
            born: super::identity::born(&self.metadata),
        }
    }

    fn unchanged(&self) -> io::Result<bool> {
        self.proved().unchanged()
    }

    fn proved(&self) -> Proved<'_> {
        Proved {
            file: &self.file,
            bytes: Proof::Bytes(&self.bytes),
        }
    }
}

#[derive(Clone, Copy)]
struct Proved<'a> {
    file: &'a File,
    bytes: Proof<'a>,
}

#[derive(Clone, Copy)]
enum Proof<'a> {
    Bytes(&'a [u8]),
    Hash(&'a str),
}

impl Proved<'_> {
    fn unchanged(&self) -> io::Result<bool> {
        let mut file = self.file;
        file.seek(io::SeekFrom::Start(0))?;
        match self.bytes {
            Proof::Bytes(bytes) => same_bytes(file, bytes),
            Proof::Hash(hash) => {
                let mut bytes = Vec::new();
                file.read_to_end(&mut bytes)?;
                Ok(crate::folder::state::hash(&bytes) == hash)
            }
        }
    }
}

fn same_bytes(mut reader: impl Read, bytes: &[u8]) -> io::Result<bool> {
    let mut chunk = vec![0; 1 << 16];
    let mut at = 0;
    loop {
        let read = match reader.read(&mut chunk) {
            Ok(0) => return Ok(at == bytes.len()),
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if bytes.get(at..at + read) != chunk.get(..read) {
            return Ok(false);
        }
        at += read;
    }
}

pub(crate) fn identity(metadata: &Metadata) -> (u64, u64) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (metadata.dev(), metadata.ino())
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        (0, 0)
    }
}

fn modified(time: std::time::SystemTime) -> Option<(u64, u32)> {
    time.duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|since| (since.as_secs(), since.subsec_nanos()))
}

fn changed_at(metadata: &Metadata) -> Option<(u64, u32)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        u64::try_from(metadata.ctime())
            .ok()
            .zip(u32::try_from(metadata.ctime_nsec()).ok())
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        None
    }
}

pub(crate) fn seconds(time: std::time::SystemTime) -> u64 {
    time.duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn written_object(written: &Metadata) -> Object {
    let (device, inode) = identity(written);
    Object {
        device,
        inode,
        length: Some(written.len()),
        modified: written.modified().ok().and_then(modified),
        hash: None,
        born: super::identity::born(written),
    }
}

#[derive(Clone, Copy)]
enum Known<'a> {
    Held {
        ours: Option<&'a Object>,
        read: Option<&'a Held>,
    },
    Recorded(&'a Displacement),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Found {
    Absent,
    Ours,
    Read,
    Other,
}

fn found(dir: &Directory, name: &Path, known: Known<'_>) -> io::Result<Found> {
    let at = match dir.entry_identity(name) {
        Ok(at) => at,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Found::Absent),
        Err(error) if error.kind() == io::ErrorKind::InvalidInput => return Ok(Found::Other),
        Err(error) => return Err(error),
    };
    let ours = match known {
        Known::Held { ours, .. } => ours,
        Known::Recorded(displacement) => displacement.ours.as_ref().map(|(_, ours)| ours),
    };
    if let Some(ours) = ours
        && (ours.device, ours.inode) == at
    {
        let (_, length, time) = dir.entry_stat(name)?;
        if ours.length == Some(length) && ours.modified == modified(time) {
            return Ok(Found::Ours);
        }
    }
    match known {
        Known::Held { read, .. } => {
            if let Some(read) = read
                && identity(&read.metadata) == at
                && read.unchanged()?
            {
                return Ok(Found::Read);
            }
        }
        Known::Recorded(displacement) => {
            let read = &displacement.read;
            if (read.device, read.inode) == at
                && read.hash.as_deref()
                    == Some(crate::folder::state::hash(&dir.read(name)?).as_str())
            {
                return Ok(Found::Read);
            }
        }
    }
    Ok(Found::Other)
}

pub(crate) fn reserved(id: &str) -> PathBuf {
    PathBuf::from(format!("{RESERVED}{id}.tmp"))
}

const RESERVED: &str = ".marfa-kept-";

pub(crate) fn is_reserved(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with(RESERVED) && name.ends_with(".tmp"))
}

fn name_of(target: &Path) -> io::Result<String> {
    target
        .to_str()
        .filter(|name| !name.contains('/'))
        .map(str::to_string)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a plain UTF-8 name"))
}

fn discard(aside: &Directory, name: &Path) -> io::Result<()> {
    match aside.unlink(name) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Retained {
    pub(crate) id: String,
    pub(crate) kind: Displaced,
    pub(crate) target: String,
    pub(crate) kept: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ours: Option<Object>,
    pub(crate) read: Object,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) changed: Option<(u64, u32)>,
    pub(crate) since: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) writers: Option<Writers>,
}

impl Retained {
    pub(crate) fn chosen(&self) -> bool {
        self.kind == Displaced::Chosen
    }
}

// Writes the person's text of `target` under a kept name of its own, as the only copy of it.
pub(crate) fn keep_text(aside: &Directory, target: &str, bytes: &[u8]) -> io::Result<Retained> {
    let id = uuid::Uuid::now_v7().simple().to_string();
    let name = reserved(&id);
    let mut file = aside.open_file(
        &name,
        OFlags::RDWR | OFlags::CREATE | OFlags::EXCL,
        Mode::from_raw_mode(0o600),
    )?;
    let kept = io::Write::write_all(&mut file, bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| aside.sync());
    if let Err(error) = kept {
        discard(aside, &name)?;
        return Err(error);
    }
    let metadata = Metadata::of(&file)?;
    let (device, inode) = identity(&metadata);
    Ok(Retained {
        id,
        kind: Displaced::Chosen,
        target: target.into(),
        kept: name_of(&name)?,
        ours: None,
        read: Object {
            device,
            inode,
            length: Some(metadata.len()),
            modified: metadata.modified().ok().and_then(modified),
            hash: Some(super::state::hash(bytes)),
            born: super::identity::born(&metadata),
        },
        changed: changed_at(&metadata),
        since: seconds(crate::clock::system_time()),
        writers: None,
    })
}

pub(crate) const RETAINED_FOR: u64 = 7 * 24 * 60 * 60;

enum LetGo {
    Gone,
    Changed,
}

fn let_go(
    guard: Guard<'_>,
    displacement: &Displacement,
    name: &Path,
    ours: Option<&Object>,
    proved: Proved<'_>,
) -> io::Result<LetGo> {
    // Taken before the bytes are checked so a later write shows, and writers asked
    // before so none can close after the answer with its last bytes unchecked.
    let metadata = Metadata::of(proved.file)?;
    let writers = guard
        .writers
        .current()
        .then(|| guard.writers.of(proved.file));
    if !proved.unchanged()? {
        return Ok(LetGo::Changed);
    }
    let (device, inode) = identity(&metadata);
    let retained = Retained {
        id: displacement.id.clone(),
        kind: displacement.kind,
        target: displacement.target.clone(),
        kept: name_of(name)?,
        ours: ours.cloned(),
        read: Object {
            device,
            inode,
            length: Some(metadata.len()),
            modified: metadata.modified().ok().and_then(modified),
            hash: displacement.read.hash.clone(),
            born: super::identity::born(&metadata),
        },
        changed: changed_at(&metadata),
        since: seconds(crate::clock::system_time()),
        writers,
    };
    if writers == Some(Writers::None) {
        replace_before_discard(guard.aside, name);
        let mark =
            |private: &Path, mark: Mark<'_>| guard.ledger.discarding(&retained, private, mark);
        match discard_checked(
            guard.aside,
            name,
            Some((device, inode)),
            |_| proved.unchanged(),
            mark,
        ) {
            Ok(Discard::Removed | Discard::Absent | Discard::Left) => return Ok(LetGo::Gone),
            Ok(Discard::Changed)
                if guard.aside.entry_identity(name).ok() != Some((device, inode)) =>
            {
                guard.ledger.kept(
                    name,
                    true,
                    "another file took the name Marfa kept a file under, so Marfa left it; check it, and delete it when it is not needed".into(),
                );
                return Ok(LetGo::Gone);
            }
            Ok(Discard::Changed) | Err(_) => {}
        }
    }
    if let Err(error) = guard.ledger.retain(&retained) {
        guard.ledger.kept(
            name,
            true,
            format!(
                "it is {} as Marfa read it before it replaced or removed the file, kept because a program may still write to it, and Marfa could not record it to look again: {error}; check it, and delete it when it is not needed",
                displacement.target
            ),
        );
    }
    Ok(LetGo::Gone)
}

#[derive(Debug)]
pub(crate) enum Settled {
    Gone,
    Discarded,
    PutBack { metadata: Metadata },
    Restored,
    Beside(PathBuf),
    Kept(Retained),
    Left,
}

pub(crate) fn settle_retained(
    dir: &Directory,
    guard: Guard<'_>,
    retained: &Retained,
    file: &File,
    writers: Writers,
    now: u64,
) -> io::Result<Settled> {
    let name = Path::new(&retained.kept);
    let metadata = Metadata::of(file)?;
    let at = identity(&metadata);
    if !is_reserved(name)
        || at != (retained.read.device, retained.read.inode)
        || guard.aside.entry_identity(name).ok() != Some(at)
    {
        return Ok(Settled::Gone);
    }
    let stated = retained.read.length == Some(metadata.len())
        && retained.read.modified == metadata.modified().ok().and_then(modified)
        && retained.changed == changed_at(&metadata);
    let proved = Proved {
        file,
        bytes: Proof::Hash(retained.read.hash.as_deref().unwrap_or_default()),
    };
    // The status is taken before the hash is recorded, so a write after it shows.
    if stated || proved.unchanged()? {
        let kept = Retained {
            read: Object {
                length: Some(metadata.len()),
                modified: metadata.modified().ok().and_then(modified),
                ..retained.read.clone()
            },
            changed: changed_at(&metadata),
            writers: Some(writers),
            ..retained.clone()
        };
        let due = match writers {
            Writers::None => true,
            Writers::Unknown => now >= retained.since.saturating_add(RETAINED_FOR),
            Writers::Open => false,
        };
        if !due {
            return Ok(Settled::Kept(kept));
        }
        if !stated || proved.unchanged()? {
            let mark =
                |private: &Path, mark: Mark<'_>| guard.ledger.discarding(retained, private, mark);
            match discard_checked(guard.aside, name, Some(at), |_| proved.unchanged(), mark)? {
                Discard::Removed => return Ok(Settled::Discarded),
                Discard::Absent => return Ok(Settled::Gone),
                Discard::Left => return Ok(Settled::Left),
                Discard::Changed => {}
            }
        }
    }
    let target = Path::new(&retained.target);
    if let Some(ours) = &retained.ours {
        let known = Known::Held {
            ours: Some(ours),
            read: None,
        };
        if found(dir, target, known)? == Found::Ours {
            match exchange_at(guard.aside, name, dir, target) {
                Ok(()) => {
                    match found(guard.aside, name, known)? {
                        Found::Ours => guard.aside.unlink(name)?,
                        Found::Absent => {}
                        Found::Read | Found::Other => {
                            keep_beside(dir, guard, target, name)?;
                        }
                    }
                    return Ok(Settled::PutBack {
                        metadata: dir.entry_metadata(target)?,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::Unsupported => {}
                Err(error) => return Err(error),
            }
        }
    }
    if retained.kind == Displaced::Withdraw {
        match rename_new_at(guard.aside, name, dir, target) {
            Ok(()) => return Ok(Settled::Restored),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::AlreadyExists | io::ErrorKind::Unsupported
                ) => {}
            Err(error) => return Err(error),
        }
    }
    keep_beside(dir, guard, target, name).map(Settled::Beside)
}

pub(crate) enum Discard {
    Removed,
    Absent,
    Changed,
    Left,
}

pub(crate) fn discard_checked(
    dir: &Directory,
    name: &Path,
    at: Option<(u64, u64)>,
    still: impl FnOnce(&Path) -> io::Result<bool>,
    mark: impl Fn(&Path, Mark<'_>) -> io::Result<()>,
) -> io::Result<Discard> {
    write_before_discard(dir, name);
    let private = reserved(&uuid::Uuid::now_v7().simple().to_string());
    mark(&private, Mark::Moving)?;
    let free = || {
        let _ = mark(&private, Mark::Free);
    };
    match rename_new_at(dir, name, dir, &private) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            free();
            return Ok(Discard::Absent);
        }
        Err(error) => {
            free();
            return Err(error);
        }
    }
    stop_if_asked(name, "crash-after-private-rename");
    let left = |reason: String| {
        let _ = mark(&private, Mark::Left(&reason));
        Ok(Discard::Left)
    };
    let same = at.is_none_or(|at| dir.entry_identity(&private).ok() == Some(at));
    let unchanged = match still(&private) {
        Ok(unchanged) => same && unchanged,
        Err(error) => {
            return left(format!(
                "Marfa could not read it as it discarded it: {error}"
            ));
        }
    };
    if unchanged {
        let removed = refuse_discard(name).and_then(|()| discard(dir, &private));
        return match removed {
            Ok(()) => {
                free();
                Ok(Discard::Removed)
            }
            Err(error) => left(format!(
                "Marfa could not delete it as it discarded it: {error}"
            )),
        };
    }
    match rename_new_at(dir, &private, dir, name) {
        Ok(()) => {
            free();
            Ok(Discard::Changed)
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => left(
            "it changed as Marfa discarded it, and another file took the name it was kept under"
                .into(),
        ),
        Err(error) => left(format!(
            "it changed as Marfa discarded it, and Marfa could not move it back: {error}"
        )),
    }
}

fn exchange_at(from_dir: &Directory, from: &Path, to_dir: &Directory, to: &Path) -> io::Result<()> {
    refuse_exchange(to)?;
    from_dir.exchange(from, to_dir, to)
}

fn replace(
    dir: &Directory,
    guard: Guard<'_>,
    target: &Path,
    temporary: &Path,
    ours: &Metadata,
    read: &Held,
) -> Result<(), Unlanded> {
    let id = uuid::Uuid::now_v7().simple().to_string();
    let waiting = reserved(&id);
    let ours = written_object(ours);
    let mut displacement = Displacement {
        id,
        kind: Displaced::Exchange,
        target: name_of(target)?,
        kept: name_of(&waiting)?,
        ours: Some((name_of(&waiting)?, ours.clone())),
        read: read.object(),
    };
    guard.ledger.record(&displacement)?;
    if let Err(error) = dir.rename(temporary, guard.aside, &waiting, false) {
        guard.ledger.clear(&displacement);
        return Err(error.into());
    }
    let known = Known::Held {
        ours: Some(&ours),
        read: Some(read),
    };
    match exchange_at(guard.aside, &waiting, dir, target) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::Unsupported => {
            return without_exchange(dir, guard, target, (&ours, read), &mut displacement);
        }
        Err(error) => {
            guard.aside.unlink(&waiting)?;
            guard.ledger.clear(&displacement);
            return Err(if error.kind() == io::ErrorKind::NotFound {
                Unlanded::Changed
            } else {
                Unlanded::Failed(error)
            });
        }
    }
    stop_if_asked(target, "crash-after-exchange");
    let landed = match found(guard.aside, &waiting, known)? {
        Found::Read => match let_go(guard, &displacement, &waiting, Some(&ours), read.proved())? {
            LetGo::Gone => Ok(()),
            LetGo::Changed => {
                put_back(dir, guard, target, &waiting, known)?;
                landed_after(dir, target, known)
            }
        },
        Found::Other => {
            put_back(dir, guard, target, &waiting, known)?;
            Err(Unlanded::Changed)
        }
        Found::Ours => {
            guard.aside.unlink(&waiting)?;
            Err(Unlanded::Changed)
        }
        Found::Absent => match found(dir, target, known)? {
            Found::Ours => Ok(()),
            _ => Err(Unlanded::Changed),
        },
    };
    guard.ledger.clear(&displacement);
    landed
}

fn without_exchange(
    dir: &Directory,
    guard: Guard<'_>,
    target: &Path,
    (ours, read): (&Object, &Held),
    displacement: &mut Displacement,
) -> Result<(), Unlanded> {
    let known = Known::Held {
        ours: Some(ours),
        read: Some(read),
    };
    let waiting = PathBuf::from(
        displacement
            .ours
            .as_ref()
            .map(|(waiting, _)| waiting.clone())
            .unwrap_or_default(),
    );
    let aside = reserved(&uuid::Uuid::now_v7().simple().to_string());
    displacement.kind = Displaced::Aside;
    displacement.kept = name_of(&aside)?;
    if let Err(error) = guard.ledger.record(displacement) {
        guard.aside.unlink(&waiting)?;
        guard.ledger.clear(displacement);
        return Err(error.into());
    }
    let withdrawn =
        refuse_aside(target).and_then(|()| rename_new_at(dir, target, guard.aside, &aside));
    if let Err(error) = withdrawn {
        guard.aside.unlink(&waiting)?;
        guard.ledger.clear(displacement);
        return Err(match error.kind() {
            io::ErrorKind::NotFound => Unlanded::Changed,
            io::ErrorKind::Unsupported => Unlanded::Failed(io::Error::new(
                io::ErrorKind::Unsupported,
                "the file system can neither swap two names nor rename without replacing, so a person's save could be lost",
            )),
            _ => Unlanded::Failed(error),
        });
    }
    stop_if_asked(target, "crash-after-withdraw");
    appear_at(dir, target, "create-in-the-gap")?;
    let landed = match found(guard.aside, &aside, known)? {
        Found::Read => match rename_new_at(guard.aside, &waiting, dir, target) {
            Ok(()) => {
                stop_if_asked(target, "crash-after-aside-landing");
                match let_go(guard, displacement, &aside, Some(ours), read.proved())? {
                    LetGo::Gone => Ok(()),
                    LetGo::Changed => {
                        put_back(dir, guard, target, &aside, known)?;
                        landed_after(dir, target, known)
                    }
                }
            }
            Err(error) => {
                guard.aside.unlink(&waiting)?;
                restore(dir, guard, target, &aside, displacement, read.proved())?;
                Err(if error.kind() == io::ErrorKind::AlreadyExists {
                    Unlanded::Changed
                } else {
                    Unlanded::Failed(error)
                })
            }
        },
        Found::Other => {
            put_back(dir, guard, target, &aside, known)?;
            guard.aside.unlink(&waiting)?;
            Err(Unlanded::Changed)
        }
        Found::Absent | Found::Ours => {
            guard.aside.unlink(&waiting)?;
            Err(Unlanded::Changed)
        }
    };
    guard.ledger.clear(displacement);
    landed
}

fn restore(
    dir: &Directory,
    guard: Guard<'_>,
    target: &Path,
    name: &Path,
    displacement: &Displacement,
    proved: Proved<'_>,
) -> io::Result<()> {
    match rename_new_at(guard.aside, name, dir, target) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            match let_go(guard, displacement, name, None, proved)? {
                LetGo::Gone => Ok(()),
                LetGo::Changed => keep_beside(dir, guard, target, name).map(drop),
            }
        }
        result => result,
    }
}

fn landed_after(dir: &Directory, target: &Path, known: Known<'_>) -> Result<(), Unlanded> {
    match found(dir, target, known)? {
        Found::Ours => Ok(()),
        _ => Err(Unlanded::Changed),
    }
}

fn put_back(
    dir: &Directory,
    guard: Guard<'_>,
    target: &Path,
    name: &Path,
    known: Known<'_>,
) -> io::Result<Option<PathBuf>> {
    appear_at(dir, target, "create-before-put-back")?;
    let beside = || keep_beside(dir, guard, target, name).map(Some);
    match found(dir, target, known)? {
        Found::Ours => {
            save_during_put_back(dir, target);
            match exchange_at(guard.aside, name, dir, target) {
                Ok(()) => match found(guard.aside, name, known)? {
                    Found::Ours => guard.aside.unlink(name).map(|()| None),
                    Found::Absent => Ok(None),
                    Found::Read | Found::Other => beside(),
                },
                Err(error) if error.kind() == io::ErrorKind::Unsupported => beside(),
                Err(error) => Err(error),
            }
        }
        Found::Absent => match rename_new_at(guard.aside, name, dir, target) {
            Ok(()) => Ok(None),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::AlreadyExists | io::ErrorKind::Unsupported
                ) =>
            {
                beside()
            }
            Err(error) => Err(error),
        },
        Found::Read | Found::Other => beside(),
    }
}

pub(crate) fn keep_beside(
    dir: &Directory,
    guard: Guard<'_>,
    target: &Path,
    name: &Path,
) -> io::Result<PathBuf> {
    let target = name_of(target)?;
    if !guard.beside {
        guard.ledger.kept(
            name,
            true,
            format!(
                "it was saved as {target} while Marfa wrote that file, and another save took that name; Marfa never sends a file under this name, so move it back yourself if it is the one you want"
            ),
        );
        return Ok(name.to_path_buf());
    }
    loop {
        // folder-files/write-displaced-none-free
        let Some(kept) = super::placement::beside(&target, |candidate| {
            dir.entry_kind(Path::new(candidate)).is_ok()
        }) else {
            guard.ledger.kept(
                name,
                true,
                format!(
                    "it was saved while Marfa replaced or removed {target}, another file took that name, and no numbered name beside it is free; move it back yourself"
                ),
            );
            return Ok(name.to_path_buf());
        };
        match rename_new_at(guard.aside, name, dir, Path::new(&kept)) {
            Ok(()) => {
                guard.ledger.kept(
                    Path::new(&kept),
                    false,
                    format!(
                        "it was saved while Marfa replaced or removed {target}, and another file took that name"
                    ),
                );
                return Ok(PathBuf::from(kept));
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                guard.ledger.kept(
                    name,
                    true,
                    format!(
                        "it was saved while Marfa replaced or removed {target}, and this volume cannot move it back without risking another save; move it back yourself"
                    ),
                );
                return Ok(name.to_path_buf());
            }
            Err(error) => return Err(error),
        }
    }
}

pub(crate) fn settle(
    dir: &Directory,
    guard: Guard<'_>,
    displacement: &Displacement,
) -> io::Result<()> {
    let target = Path::new(&displacement.target);
    let known = Known::Recorded(displacement);
    let mut names = vec![displacement.kept.as_str()];
    if let Some((waiting, _)) = &displacement.ours
        && *waiting != displacement.kept
    {
        names.push(waiting);
    }
    for name in names {
        let name = Path::new(name);
        if !is_reserved(name) {
            continue;
        }
        match found(guard.aside, name, known)? {
            Found::Absent => {}
            Found::Ours => guard.aside.unlink(name)?,
            Found::Read => {
                let file = guard.aside.open_file(name, OFlags::RDONLY, Mode::empty())?;
                if identity(&Metadata::of(&file)?)
                    != (displacement.read.device, displacement.read.inode)
                {
                    drop(put_back(dir, guard, target, name, known)?);
                    continue;
                }
                let proved = Proved {
                    file: &file,
                    bytes: Proof::Hash(displacement.read.hash.as_deref().unwrap_or_default()),
                };
                settle_read(dir, guard, displacement, name, proved)?;
            }
            Found::Other => drop(put_back(dir, guard, target, name, known)?),
        }
    }
    guard.ledger.clear(displacement);
    Ok(())
}

fn settle_read(
    dir: &Directory,
    guard: Guard<'_>,
    displacement: &Displacement,
    name: &Path,
    proved: Proved<'_>,
) -> io::Result<()> {
    let target = Path::new(&displacement.target);
    let known = Known::Recorded(displacement);
    match (displacement.kind, found(dir, target, known)?) {
                (Displaced::Aside, Found::Absent) if waits(guard, displacement)? => {
                    restore(dir, guard, target, name, displacement, proved)?
                }
                (Displaced::Aside | Displaced::Exchange, Found::Absent) => guard.ledger.kept(
                    name,
                    true,
                    format!(
                        "it is {} as Marfa read it before it replaced the file, which was then deleted; it is kept rather than put back over that delete, so delete it when it is not needed",
                        displacement.target
                    ),
                ),
                (_, at) => {
                    let ours = displacement
                        .ours
                        .as_ref()
                        .filter(|_| at == Found::Ours)
                        .map(|(_, ours)| ours);
                    if let LetGo::Changed = let_go(guard, displacement, name, ours, proved)? {
                        drop(put_back(dir, guard, target, name, known)?);
                    }
                }
    }
    Ok(())
}

fn waits(guard: Guard<'_>, displacement: &Displacement) -> io::Result<bool> {
    let Some((waiting, _)) = &displacement.ours else {
        return Ok(false);
    };
    Ok(found(
        guard.aside,
        Path::new(waiting),
        Known::Recorded(displacement),
    )? == Found::Ours)
}

/// Never falls back to an existence check then a replacing rename where no-replace is unsupported.
pub(crate) fn rename_new_at(
    from_dir: &Directory,
    from: &Path,
    to_dir: &Directory,
    to: &Path,
) -> io::Result<()> {
    refuse_publication(to)?;
    from_dir.rename(from, to_dir, to, true)
}

pub(crate) fn remove_at(
    dir: &Directory,
    guard: Guard<'_>,
    target: &Path,
    still: impl FnOnce(&[u8]) -> bool,
) -> io::Result<bool> {
    remove_checked_at(dir, guard, target, still).map_err(|error| match error {
        RemoveError::Read(error) | RemoveError::Remove(error) => error,
    })
}

pub(crate) enum RemoveError {
    Read(io::Error),
    Remove(io::Error),
}

pub(crate) fn remove_checked_at(
    dir: &Directory,
    guard: Guard<'_>,
    target: &Path,
    still: impl FnOnce(&[u8]) -> bool,
) -> Result<bool, RemoveError> {
    Ok(matches!(
        withdraw_at(dir, guard, target, still, || Ok(()))?,
        Withdrawal::Removed
    ))
}

#[derive(Debug)]
pub(crate) enum Withdrawal {
    Absent,
    Kept(Option<PathBuf>),
    Removed,
    Undone(io::Error),
}

pub(crate) fn withdraw_at(
    dir: &Directory,
    guard: Guard<'_>,
    target: &Path,
    still: impl FnOnce(&[u8]) -> bool,
    then: impl FnOnce() -> io::Result<()>,
) -> Result<Withdrawal, RemoveError> {
    save_meanwhile(dir, target);
    let read = match Held::take(dir, target) {
        Ok(Some(read)) => read,
        Ok(None) => return Ok(Withdrawal::Absent),
        Err(error) => return Err(RemoveError::Read(error)),
    };
    if !still(&read.bytes) {
        return Ok(Withdrawal::Kept(None));
    }
    if guard.writers.of(&read.file) == Writers::Open {
        return Err(RemoveError::Remove(busy()));
    }
    save_after_last_look(dir, target);
    write_after_last_look(dir, target);
    let id = uuid::Uuid::now_v7().simple().to_string();
    let aside = reserved(&id);
    let displacement = Displacement {
        id,
        kind: Displaced::Withdraw,
        target: name_of(target).map_err(RemoveError::Remove)?,
        kept: name_of(&aside).map_err(RemoveError::Remove)?,
        ours: None,
        read: read.object(),
    };
    guard
        .ledger
        .record(&displacement)
        .map_err(RemoveError::Remove)?;
    // Asked of `target`, the name a fixture knows: the rename itself asks only of `aside`.
    let moved =
        refuse_publication(target).and_then(|()| rename_new_at(dir, target, guard.aside, &aside));
    if let Err(error) = moved {
        guard.ledger.clear(&displacement);
        return match error.kind() {
            io::ErrorKind::NotFound => Ok(Withdrawal::Absent),
            io::ErrorKind::Unsupported => Err(RemoveError::Remove(io::Error::new(
                io::ErrorKind::Unsupported,
                "the volume cannot rename a file without replacing another, so Marfa leaves it rather than risk a save made as it goes",
            ))),
            _ => Err(RemoveError::Remove(error)),
        };
    }
    stop_if_asked(target, "crash-after-withdraw");
    refuse_withdraw_look(target).map_err(RemoveError::Remove)?;
    let known = Known::Held {
        ours: None,
        read: Some(&read),
    };
    let withdrawn = (|| match found(guard.aside, &aside, known)? {
        Found::Read => match then() {
            Ok(()) => match let_go(guard, &displacement, &aside, None, read.proved())? {
                LetGo::Gone => Ok(Withdrawal::Removed),
                LetGo::Changed => Ok(Withdrawal::Kept(put_back(
                    dir, guard, target, &aside, known,
                )?)),
            },
            Err(error) => {
                restore(dir, guard, target, &aside, &displacement, read.proved())?;
                Ok(Withdrawal::Undone(error))
            }
        },
        Found::Other => Ok(Withdrawal::Kept(put_back(
            dir, guard, target, &aside, known,
        )?)),
        Found::Absent | Found::Ours => Ok(Withdrawal::Kept(None)),
    })()
    .map_err(RemoveError::Remove)?;
    guard.ledger.clear(&displacement);
    Ok(withdrawn)
}

#[cfg(target_os = "macos")]
fn keep_attributes(from: &File, to: &File) {
    use xattr::FileExt;
    let Ok(names) = from.list_xattr() else {
        return;
    };
    for name in names {
        if let Ok(Some(value)) = from.get_xattr(&name) {
            let _ = to.set_xattr(&name, &value);
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn keep_attributes(_from: &File, _to: &File) {}

#[cfg(target_os = "macos")]
fn keep_creation_date(from: &Metadata, to: &File) {
    use std::os::macos::fs::FileTimesExt;
    // A date `identity::born` gives none for would leave the new file unread by every scan.
    if super::identity::born(from).is_some()
        && let Ok(created) = from.created()
    {
        let _ = to.set_times(std::fs::FileTimes::new().set_created(created));
    }
}

#[cfg(not(target_os = "macos"))]
fn keep_creation_date(_from: &Metadata, _to: &File) {}

pub(crate) fn left_behind(path: &Path) -> bool {
    let Some(pid) = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix(".marfa-"))
        .and_then(|rest| rest.strip_suffix(".tmp"))
        .and_then(|rest| rest.split_once('-'))
        .filter(|(_, count)| count.parse::<u64>().is_ok())
        .and_then(|(pid, _)| pid.parse::<i32>().ok())
    else {
        return false;
    };
    pid != std::process::id().cast_signed() && !running(pid)
}

#[cfg(unix)]
fn running(pid: i32) -> bool {
    match rustix::process::Pid::from_raw(pid) {
        Some(pid) => !matches!(
            rustix::process::test_kill_process(pid),
            Err(rustix::io::Errno::SRCH)
        ),
        None => true,
    }
}

#[cfg(not(unix))]
fn running(_pid: i32) -> bool {
    true
}

fn aside_name() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    PathBuf::from(format!(
        ".marfa-{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

fn beside(dir: &Directory) -> io::Result<(File, PathBuf)> {
    loop {
        let path = aside_name();
        match dir.open_file(
            &path,
            OFlags::RDWR | OFlags::CREATE | OFlags::EXCL,
            Mode::from_raw_mode(0o666),
        ) {
            Ok(file) => return Ok((file, path)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct Memory {
    pub(crate) rows: std::cell::RefCell<Vec<Displacement>>,
    pub(crate) kept: std::cell::RefCell<Vec<(PathBuf, String)>>,
    pub(crate) retained: std::cell::RefCell<Vec<Retained>>,
    pub(crate) full: std::cell::Cell<bool>,
}

#[cfg(test)]
impl Ledger for Memory {
    fn record(&self, displacement: &Displacement) -> io::Result<()> {
        if self.full.get() {
            return Err(io::Error::from(io::ErrorKind::StorageFull));
        }
        let mut rows = self.rows.borrow_mut();
        rows.retain(|row| row.id != displacement.id);
        rows.push(displacement.clone());
        Ok(())
    }

    fn clear(&self, displacement: &Displacement) {
        self.rows
            .borrow_mut()
            .retain(|row| row.id != displacement.id);
    }

    fn kept(&self, name: &Path, _aside: bool, reason: String) {
        self.kept.borrow_mut().push((name.to_path_buf(), reason));
    }

    fn retain(&self, retained: &Retained) -> io::Result<()> {
        if self.full.get() {
            return Err(io::Error::from(io::ErrorKind::StorageFull));
        }
        let mut kept = self.retained.borrow_mut();
        kept.retain(|row| row.id != retained.id);
        kept.push(retained.clone());
        Ok(())
    }

    fn discarding(&self, _: &Retained, _: &Path, _: Mark<'_>) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
impl Memory {
    pub(crate) fn settle(&self, dir: &Directory, guard: Guard<'_>, now: u64) -> Vec<Settled> {
        let rows = self.retained.take();
        let files: Vec<_> = rows
            .iter()
            .map(|row| {
                guard
                    .aside
                    .open_file(Path::new(&row.kept), OFlags::RDONLY, Mode::empty())
            })
            .collect();
        guard.writers.fresh();
        let mut settled = Vec::new();
        for (row, file) in rows.iter().zip(files) {
            let Ok(file) = file else {
                settled.push(Settled::Gone);
                continue;
            };
            let writers = guard.writers.of(&file);
            let outcome = settle_retained(dir, guard, row, &file, writers, now).unwrap();
            if let Settled::Kept(kept) = &outcome {
                self.retained.borrow_mut().push(kept.clone());
            }
            settled.push(outcome);
        }
        settled
    }
}

#[cfg(test)]
pub(crate) fn land(
    target: &Path,
    fill: impl FnOnce(&mut File, &Path) -> io::Result<()>,
    still: impl FnOnce(Option<&[u8]>) -> bool,
) -> Result<(), Unlanded> {
    let dir = Directory::open(&target.parent().unwrap().canonicalize()?)?;
    let ledger = Memory::default();
    let guard = Guard {
        aside: &dir,
        ledger: &ledger,
        beside: true,
        writers: &Census::default(),
    };
    let landed = land_at(
        &dir,
        guard,
        Path::new(target.file_name().unwrap()),
        fill,
        still,
    )
    .map(drop);
    ledger.settle(&dir, guard, now());
    landed
}

#[cfg(test)]
fn now() -> u64 {
    seconds(crate::clock::system_time())
}

#[cfg(test)]
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    rename_new_at(
        &Directory::open(&from.parent().unwrap().canonicalize()?)?,
        Path::new(from.file_name().unwrap()),
        &Directory::open(&to.parent().unwrap().canonicalize()?)?,
        Path::new(to.file_name().unwrap()),
    )
}

#[cfg(test)]
fn remove(target: &Path, still: impl FnOnce(&[u8]) -> bool) -> io::Result<bool> {
    let dir = Directory::open(&target.parent().unwrap().canonicalize()?)?;
    let ledger = Memory::default();
    let guard = Guard {
        aside: &dir,
        ledger: &ledger,
        beside: true,
        writers: &Census::default(),
    };
    let removed = remove_at(&dir, guard, Path::new(target.file_name().unwrap()), still);
    ledger.settle(&dir, guard, now());
    removed
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "macos")]
    use super::super::test_support::{created_years_ago, set_created};
    use super::*;

    fn leftovers(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect()
    }

    fn counted(run: impl FnOnce()) -> (u32, u32) {
        COUNTS.with(|counts| counts.set((0, 0)));
        run();
        COUNTS.with(std::cell::Cell::get)
    }

    fn land_ordered(dir: &Path, unflushed: &Unflushed, name: &str) {
        let dir = Directory::open(dir).unwrap();
        let ledger = Memory::default();
        land_ordered_at(
            &dir,
            Guard {
                aside: &dir,
                ledger: &ledger,
                beside: true,
                writers: &Census::default(),
            },
            unflushed,
            Path::new(name),
            |file, _| file.write_all(b"text"),
            |_| true,
        )
        .unwrap();
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    #[test]
    fn files_landed_in_order_are_followed_by_one_full_flush() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let handle = Directory::open(&root).unwrap();
        let unflushed = Unflushed::default();
        let (barriers, fulls) = counted(|| {
            for name in ["a.md", "b.md", "c.md"] {
                land_ordered(&root, &unflushed, name);
            }
        });
        assert_eq!(
            (barriers, fulls),
            (6, 0),
            "a barrier on each file and directory"
        );
        assert_eq!(counted(|| unflushed.flush(&handle).unwrap()), (0, 1));
        assert_eq!(counted(|| unflushed.flush(&handle).unwrap()), (0, 0));
        assert_eq!(std::fs::read(root.join("b.md")).unwrap(), b"text");
    }

    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    #[test]
    fn without_a_cheaper_flush_a_landing_is_a_full_one_and_nothing_waits() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let handle = Directory::open(&root).unwrap();
        let unflushed = Unflushed::default();
        let (barriers, fulls) = counted(|| land_ordered(&root, &unflushed, "a.md"));
        assert_eq!((barriers, fulls), (0, 2));
        assert_eq!(counted(|| unflushed.flush(&handle).unwrap()), (0, 0));
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    #[test]
    fn one_folders_flush_leaves_the_files_another_folder_landed_waiting() {
        let (one, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let one_root = one.path().canonicalize().unwrap();
        let other_root = other.path().canonicalize().unwrap();
        let (mine, theirs) = (Unflushed::default(), Unflushed::default());
        land_ordered(&one_root, &mine, "a.md");
        land_ordered(&other_root, &theirs, "b.md");
        let (one_dir, other_dir) = (
            Directory::open(&one_root).unwrap(),
            Directory::open(&other_root).unwrap(),
        );
        assert_eq!(counted(|| mine.flush(&one_dir).unwrap()), (0, 1));
        assert_eq!(counted(|| theirs.flush(&other_dir).unwrap()), (0, 1));
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    #[test]
    fn a_file_system_without_the_ordering_flush_gets_the_full_one() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        FORCE_BARRIER_ERROR.with(|force| force.set(Some(libc::ENOTSUP)));
        let (barriers, fulls) = counted(|| land_ordered(&root, &Unflushed::default(), "a.md"));
        FORCE_BARRIER_ERROR.with(|force| force.set(None));
        assert_eq!((barriers, fulls), (0, 2));
        assert_eq!(std::fs::read(root.join("a.md")).unwrap(), b"text");
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    #[test]
    fn a_directory_whose_barrier_fails_is_synced_in_full() {
        let dir = tempfile::tempdir().unwrap();
        let handle = Directory::open(&dir.path().canonicalize().unwrap()).unwrap();
        // The witness: where the barrier works, no full sync is made.
        assert_eq!(counted(|| order_dir(&handle).unwrap()), (1, 0));
        FORCE_BARRIER_ERROR.with(|force| force.set(Some(libc::EIO)));
        let after_failure = counted(|| order_dir(&handle).unwrap());
        FORCE_BARRIER_ERROR.with(|force| force.set(None));
        assert_eq!(after_failure, (0, 1));
    }

    #[test]
    fn a_landing_that_fails_waits_for_no_flush() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let handle = Directory::open(&root).unwrap();
        let unflushed = Unflushed::default();
        let ledger = Memory::default();
        let failed = land_ordered_at(
            &handle,
            Guard {
                aside: &handle,
                ledger: &ledger,
                beside: true,
                writers: &Census::default(),
            },
            &unflushed,
            Path::new("a.md"),
            |_, _| Err(io::Error::other("the disk is full")),
            |_| true,
        );
        assert!(failed.is_err());
        assert_eq!(counted(|| unflushed.flush(&handle).unwrap()), (0, 0));
    }

    #[test]
    fn an_absent_target_cannot_be_replaced_after_its_last_check() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let target = root.join("note.md");
        let failed = write(&target, b"from the server", |found| {
            assert!(found.is_none());
            std::fs::write(&target, b"appeared meanwhile").unwrap();
            true
        });
        assert!(matches!(failed, Err(Unlanded::Changed)));
        assert_eq!(std::fs::read(&target).unwrap(), b"appeared meanwhile");
        assert!(leftovers(dir.path()).is_empty());
        std::fs::remove_file(&target).unwrap();
        write(&target, b"from the server", |found| found.is_none()).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"from the server");
    }

    #[cfg(unix)]
    #[test]
    fn a_move_refuses_existing_files_and_dangling_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("source");
        let to = dir.path().join("destination");
        std::fs::write(&from, b"source").unwrap();
        std::fs::write(&to, b"destination").unwrap();
        assert_eq!(
            rename_new(&from, &to).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read(&from).unwrap(), b"source");
        assert_eq!(std::fs::read(&to).unwrap(), b"destination");
        std::fs::remove_file(&to).unwrap();
        std::os::unix::fs::symlink("missing", &to).unwrap();
        assert_eq!(
            rename_new(&from, &to).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read_link(&to).unwrap(), Path::new("missing"));
        assert_eq!(std::fs::read(&from).unwrap(), b"source");
        std::fs::remove_file(&to).unwrap();
        rename_new(&from, &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"source");
        assert!(!from.exists());
    }

    #[test]
    fn a_write_that_fails_part_way_leaves_the_old_file_whole() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let target = root.join("note.md");
        std::fs::write(&target, b"the person's whole text").unwrap();
        let failed = land(
            &target,
            |file, _| {
                file.write_all(b"half")?;
                Err(io::Error::other("the disk is full"))
            },
            |_| true,
        );
        assert!(matches!(failed, Err(Unlanded::Failed(_))));
        assert_eq!(
            std::fs::read(&target).unwrap(),
            b"the person's whole text",
            "a write that failed after it began left the file cut short, and the next scan sends what is left as an edit"
        );
        assert!(leftovers(dir.path()).is_empty());
        // The witness: the same write that does not fail lands.
        write(&target, b"new text", |_| true).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new text");
        assert!(leftovers(dir.path()).is_empty());
    }

    #[test]
    fn a_target_changed_before_the_rename_is_left_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let target = root.join("note.md");
        std::fs::write(&target, b"as last written").unwrap();
        let changed = land(
            &target,
            |file, _| {
                std::fs::write(&target, b"the person's save")?;
                file.write_all(b"from the server")
            },
            |found| found == Some(b"as last written".as_slice()),
        );
        assert!(matches!(changed, Err(Unlanded::Changed)));
        assert_eq!(std::fs::read(&target).unwrap(), b"the person's save");
        assert!(leftovers(dir.path()).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_file_written_anew_keeps_its_permission_and_gets_a_new_inode() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let target = root.join("tool.sh");
        std::fs::write(&target, b"old").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o750)).unwrap();
        let before = std::fs::metadata(&target).unwrap().ino();
        write(&target, b"new", |_| true).unwrap();
        let after = std::fs::metadata(&target).unwrap();
        assert_ne!(after.ino(), before, "the file was written in place");
        assert_eq!(after.permissions().mode() & 0o777, 0o750);
    }

    #[test]
    fn a_file_left_by_a_process_no_longer_running_is_named_left_behind() {
        let dir = tempfile::tempdir().unwrap();
        let mut ended = std::process::Command::new("true").spawn().unwrap();
        let gone = ended.id();
        ended.wait().unwrap();
        let left = dir.path().join(format!(".marfa-{gone}-0.tmp"));
        assert!(left_behind(&left));
        // The witness: this process's own is not, nor a name it never writes.
        let own = dir
            .path()
            .join(format!(".marfa-{}-0.tmp", std::process::id()));
        assert!(!left_behind(&own));
        assert!(!left_behind(&dir.path().join(format!(".marfa-{gone}.tmp"))));
        assert!(!left_behind(&dir.path().join("notes.tmp")));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_file_written_anew_keeps_its_other_attributes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let target = root.join("note.md");
        std::fs::write(&target, b"old").unwrap();
        xattr::set(&target, "com.example.kept", b"yes").unwrap();
        write(&target, b"new", |_| true).unwrap();
        assert_eq!(
            xattr::get(&target, "com.example.kept").unwrap().as_deref(),
            Some(b"yes".as_slice())
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_file_written_anew_keeps_its_creation_date_and_a_new_file_gets_the_current_one() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let target = root.join("note.md");
        let began = std::time::SystemTime::now();
        write(&target, b"old", |_| true).unwrap();
        assert!(std::fs::metadata(&target).unwrap().created().unwrap() >= began);
        let created = created_years_ago(&target);
        write(&target, b"new", |_| true).unwrap();
        let after = std::fs::metadata(&target).unwrap();
        assert_eq!(after.created().unwrap(), created);
        assert!(after.modified().unwrap() >= began);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_creation_date_that_tells_no_file_apart_is_not_kept() {
        for created in [
            std::time::UNIX_EPOCH,
            std::time::UNIX_EPOCH - std::time::Duration::from_secs(86_400),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let target = root.join("note.md");
            std::fs::write(&target, b"old").unwrap();
            set_created(&target, created);
            let before = std::fs::metadata(&target).unwrap();
            assert_eq!(before.created().unwrap(), created);
            write(&target, b"new", |_| true).unwrap();
            let after = Metadata::at(&target).unwrap();
            assert!(super::super::identity::born(&after).is_some());
        }
    }

    #[test]
    fn removes_only_what_is_still_the_callers() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let target = root.join("note.md");
        std::fs::write(&target, b"edited since").unwrap();
        assert!(!remove(&target, |found| found == b"as written").unwrap());
        assert!(target.exists());
        assert!(remove(&target, |found| found == b"edited since").unwrap());
        assert!(!target.exists());
        assert!(!remove(&target, |_| true).unwrap());
    }
    fn save_atomically(target: &Path, bytes: &[u8]) {
        let staged = target.with_file_name("editor-save.swp");
        std::fs::write(&staged, bytes).unwrap();
        std::fs::rename(&staged, target).unwrap();
    }

    #[test]
    fn a_save_renamed_over_the_target_after_the_last_look_survives_a_write() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let target = root.join("note.md");
        std::fs::write(&target, b"as last written").unwrap();
        let landed = land(
            &target,
            |file, _| file.write_all(b"from the server"),
            |found| {
                let same = found == Some(b"as last written".as_slice());
                save_atomically(&target, b"the person's save");
                same
            },
        );
        assert!(matches!(landed, Err(Unlanded::Changed)), "{landed:?}");
        assert_eq!(std::fs::read(&target).unwrap(), b"the person's save");
        assert!(leftovers(&root).is_empty(), "{:?}", leftovers(&root));
        // The witness: with no save, the same write lands.
        std::fs::write(&target, b"as last written").unwrap();
        land(
            &target,
            |file, _| file.write_all(b"from the server"),
            |found| found == Some(b"as last written".as_slice()),
        )
        .unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"from the server");
        assert!(leftovers(&root).is_empty());
    }

    #[test]
    fn a_save_renamed_over_the_target_after_the_last_look_survives_a_removal() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let target = root.join("note.md");
        std::fs::write(&target, b"as last written").unwrap();
        let removed = remove(&target, |found| {
            let same = found == b"as last written";
            save_atomically(&target, b"the person's save");
            same
        })
        .unwrap();
        assert!(!removed);
        assert_eq!(std::fs::read(&target).unwrap(), b"the person's save");
        assert!(leftovers(&root).is_empty(), "{:?}", leftovers(&root));
        // The witness: with no save, the same removal removes it.
        std::fs::write(&target, b"as last written").unwrap();
        assert!(remove(&target, |found| found == b"as last written").unwrap());
        assert!(!target.exists());
        assert!(leftovers(&root).is_empty());
    }

    fn reserved_left(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| is_reserved(Path::new(name)))
            .collect()
    }

    #[cfg(debug_assertions)]
    const SAVED: &[u8] = b"as last writtensaved after the last look\n";

    struct Place {
        _temp: tempfile::TempDir,
        root: PathBuf,
        dir: Directory,
        ledger: Memory,
        census: Census,
    }

    impl Place {
        fn new(text: Option<&[u8]>) -> Place {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().canonicalize().unwrap();
            if let Some(text) = text {
                std::fs::write(root.join("note.md"), text).unwrap();
                #[cfg(target_os = "macos")]
                created_years_ago(&root.join("note.md"));
            }
            let dir = Directory::open(&root).unwrap();
            Place {
                _temp: temp,
                root,
                dir,
                ledger: Memory::default(),
                census: Census::default(),
            }
        }

        fn guard(&self) -> Guard<'_> {
            Guard {
                aside: &self.dir,
                ledger: &self.ledger,
                beside: true,
                writers: &self.census,
            }
        }

        fn write(&self, still: &[u8]) -> Result<Metadata, Unlanded> {
            land_at(
                &self.dir,
                self.guard(),
                Path::new("note.md"),
                |file, _| file.write_all(b"from the server"),
                |found| found == Some(still),
            )
        }

        fn remove(&self, still: &[u8]) -> io::Result<bool> {
            remove_at(&self.dir, self.guard(), Path::new("note.md"), |found| {
                found == still
            })
        }

        fn read(&self, name: &str) -> Vec<u8> {
            std::fs::read(self.root.join(name)).unwrap()
        }

        #[cfg(debug_assertions)]
        fn settle(&self) {
            let rows = self.ledger.rows.borrow().clone();
            for row in rows {
                settle(&self.dir, self.guard(), &row).unwrap();
            }
            assert!(self.ledger.rows.borrow().is_empty());
            self.ledger.settle(&self.dir, self.guard(), now());
        }

        fn clean(&self) {
            self.ledger.settle(&self.dir, self.guard(), now());
            assert!(
                leftovers(&self.root).is_empty(),
                "{:?}",
                leftovers(&self.root)
            );
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_second_save_as_the_first_goes_back_is_kept_beside_it() {
        let place = Place::new(Some(b"as last written"));
        let _first = crate::fault::fail_on_this_thread("save-after-last-look");
        let _second = crate::fault::fail_on_this_thread("save-during-put-back");
        let landed = place.write(b"as last written");
        assert!(matches!(landed, Err(Unlanded::Changed)), "{landed:?}");
        assert_eq!(place.read("note.md"), SAVED);
        assert_eq!(place.read("note (2).md"), b"from the serversaved again\n");
        let kept = place.ledger.kept.borrow();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].0, Path::new("note (2).md"));
        assert!(place.ledger.rows.borrow().is_empty());
        place.clean();
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_write_stopped_after_the_exchange_is_settled_by_the_next_pass() {
        for saved in [false, true] {
            let place = Place::new(Some(b"as last written"));
            let stopped = {
                let _stop = crate::fault::fail_on_this_thread("crash-after-exchange");
                let _save =
                    saved.then(|| crate::fault::fail_on_this_thread("save-after-last-look"));
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    place.write(b"as last written")
                }))
            };
            assert!(stopped.is_err());
            assert_eq!(place.ledger.rows.borrow().len(), 1);
            assert_eq!(reserved_left(&place.root).len(), 1);
            place.settle();
            assert_eq!(
                place.read("note.md"),
                if saved {
                    SAVED
                } else {
                    b"from the server".as_slice()
                }
            );
            assert!(place.ledger.kept.borrow().is_empty());
            place.clean();
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_removal_stopped_after_the_withdraw_is_settled_by_the_next_pass() {
        for saved in [false, true] {
            let place = Place::new(Some(b"as last written"));
            let stopped = {
                let _stop = crate::fault::fail_on_this_thread("crash-after-withdraw");
                let _save =
                    saved.then(|| crate::fault::fail_on_this_thread("save-after-last-look"));
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    place.remove(b"as last written")
                }))
            };
            assert!(stopped.is_err());
            assert!(!place.root.join("note.md").exists());
            assert_eq!(reserved_left(&place.root).len(), 1);
            place.settle();
            if saved {
                assert_eq!(place.read("note.md"), SAVED);
            } else {
                assert!(!place.root.join("note.md").exists());
            }
            place.clean();
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn without_an_exchange_a_write_moves_the_file_aside_first() {
        let place = Place::new(Some(b"as last written"));
        let _unsupported = crate::fault::fail_on_this_thread("rename-exchange-unsupported");
        place.write(b"as last written").unwrap();
        assert_eq!(place.read("note.md"), b"from the server");
        place.clean();

        std::fs::write(place.root.join("note.md"), b"as last written").unwrap();
        {
            let _save = crate::fault::fail_on_this_thread("save-after-last-look");
            let landed = place.write(b"as last written");
            assert!(matches!(landed, Err(Unlanded::Changed)), "{landed:?}");
        }
        assert_eq!(place.read("note.md"), SAVED);
        place.clean();

        std::fs::write(place.root.join("note.md"), b"as last written").unwrap();
        {
            let _gap = crate::fault::fail_on_this_thread("create-in-the-gap");
            let landed = place.write(b"as last written");
            assert!(matches!(landed, Err(Unlanded::Changed)), "{landed:?}");
        }
        assert_eq!(place.read("note.md"), b"appeared meanwhile\n");
        assert!(place.ledger.rows.borrow().is_empty());
        place.clean();
    }

    #[cfg(debug_assertions)]
    #[test]
    fn without_an_exchange_a_write_stopped_in_the_gap_puts_the_file_back() {
        let place = Place::new(Some(b"as last written"));
        let stopped = {
            let _unsupported = crate::fault::fail_on_this_thread("rename-exchange-unsupported");
            let _stop = crate::fault::fail_on_this_thread("crash-after-withdraw");
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                place.write(b"as last written")
            }))
        };
        assert!(stopped.is_err());
        assert!(!place.root.join("note.md").exists());
        assert_eq!(reserved_left(&place.root).len(), 2);
        place.settle();
        assert_eq!(place.read("note.md"), b"as last written");
        place.clean();
    }

    #[cfg(debug_assertions)]
    #[test]
    fn with_neither_an_exchange_nor_a_rename_that_replaces_nothing_the_file_stays() {
        let place = Place::new(Some(b"as last written"));
        {
            let _exchange = crate::fault::fail_on_this_thread("rename-exchange-unsupported");
            let _new = crate::fault::fail_on_this_thread("rename-new-unsupported");
            let landed = place.write(b"as last written");
            assert!(
                matches!(&landed, Err(Unlanded::Failed(error)) if error.kind() == io::ErrorKind::Unsupported),
                "{landed:?}"
            );
        }
        assert_eq!(place.read("note.md"), b"as last written");
        assert!(place.ledger.rows.borrow().is_empty());
        place.clean();
        // The witness: with either one, the write lands.
        {
            let _exchange = crate::fault::fail_on_this_thread("rename-exchange-unsupported");
            place.write(b"as last written").unwrap();
        }
        assert_eq!(place.read("note.md"), b"from the server");
        place.clean();
    }

    #[cfg(debug_assertions)]
    #[test]
    fn without_a_rename_that_replaces_nothing_a_removal_leaves_the_file() {
        let place = Place::new(Some(b"as last written"));
        {
            let _new = crate::fault::fail_on_this_thread("rename-new-unsupported");
            let removed = place.remove(b"as last written");
            assert!(
                matches!(&removed, Err(error) if error.kind() == io::ErrorKind::Unsupported),
                "{removed:?}"
            );
        }
        assert_eq!(place.read("note.md"), b"as last written");
        assert!(reserved_left(&place.root).is_empty());
        assert!(place.ledger.rows.borrow().is_empty());
        place.clean();
        // The witness: where the volume can, the same removal removes it.
        assert!(place.remove(b"as last written").unwrap());
        assert!(!place.root.join("note.md").exists());
        place.clean();
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_file_deleted_after_a_stopped_exchange_is_not_brought_back() {
        let place = Place::new(Some(b"as last written"));
        let stopped = {
            let _stop = crate::fault::fail_on_this_thread("crash-after-exchange");
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                place.write(b"as last written")
            }))
        };
        assert!(stopped.is_err());
        assert_eq!(place.read("note.md"), b"from the server");
        std::fs::remove_file(place.root.join("note.md")).unwrap();
        place.settle();
        assert!(
            !place.root.join("note.md").exists(),
            "the person's delete was undone"
        );
        let left = reserved_left(&place.root);
        assert_eq!(left.len(), 1);
        assert_eq!(place.read(&left[0]), b"as last written");
        assert_eq!(place.ledger.kept.borrow()[0].0, Path::new(&left[0]));
    }

    struct Widest<'a> {
        bytes: &'a [u8],
        widest: usize,
    }

    impl Read for Widest<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.widest = self.widest.max(buffer.len());
            let read = self.bytes.read(buffer)?;
            Ok(read)
        }
    }

    #[test]
    fn a_large_file_is_compared_a_chunk_at_a_time() {
        let bytes = vec![7u8; 4 << 20];
        let mut reader = Widest {
            bytes: &bytes,
            widest: 0,
        };
        assert!(same_bytes(&mut reader, &bytes).unwrap());
        assert!(
            reader.widest <= 1 << 16,
            "read {} bytes at once",
            reader.widest
        );
        let mut longer = bytes.clone();
        longer.push(1);
        for (on_disk, read) in [(&longer[..], &bytes[..]), (&bytes[..], &longer[..])] {
            let mut reader = Widest {
                bytes: on_disk,
                widest: 0,
            };
            assert!(!same_bytes(&mut reader, read).unwrap());
        }
        let mut changed = bytes.clone();
        changed[3 << 20] = 8;
        assert!(!same_bytes(changed.as_slice(), &bytes).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_made_at_the_path_after_the_last_look_stays() {
        let place = Place::new(Some(b"as last written"));
        let target = place.root.join("note.md");
        let link = || {
            std::fs::remove_file(&target).unwrap();
            std::os::unix::fs::symlink("elsewhere.md", &target).unwrap();
        };
        let landed = land_at(
            &place.dir,
            place.guard(),
            Path::new("note.md"),
            |file, _| file.write_all(b"from the server"),
            |found| {
                link();
                found == Some(b"as last written".as_slice())
            },
        );
        assert!(matches!(landed, Err(Unlanded::Changed)), "{landed:?}");
        assert_eq!(
            std::fs::read_link(&target).unwrap(),
            Path::new("elsewhere.md")
        );
        place.clean();

        std::fs::remove_file(&target).unwrap();
        std::fs::write(&target, b"as last written").unwrap();
        let removed = remove_at(&place.dir, place.guard(), Path::new("note.md"), |found| {
            link();
            found == b"as last written"
        })
        .unwrap();
        assert!(!removed);
        assert_eq!(
            std::fs::read_link(&target).unwrap(),
            Path::new("elsewhere.md")
        );
        assert!(place.ledger.rows.borrow().is_empty());
        place.clean();
    }

    #[cfg(unix)]
    #[test]
    fn a_read_only_file_or_folder_is_left_as_it_is() {
        use std::os::unix::fs::PermissionsExt;
        let place = Place::new(Some(b"as last written"));
        let target = place.root.join("note.md");
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o444)).unwrap();
        let landed = place.write(b"as last written");
        assert!(matches!(landed, Err(Unlanded::Failed(_))), "{landed:?}");
        assert_eq!(place.read("note.md"), b"as last written");
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();
        {
            let _locked = crate::test_folders::locked(&place.root, 0o555);
            assert!(place.write(b"as last written").is_err());
            assert!(place.remove(b"as last written").is_err());
            assert_eq!(place.read("note.md"), b"as last written");
        }
        assert!(place.ledger.rows.borrow().is_empty());
        place.clean();
        // The witness: unlocked, both land.
        place.write(b"as last written").unwrap();
        assert!(place.remove(b"from the server").unwrap());
        place.clean();
    }

    #[test]
    fn a_displacement_that_cannot_be_recorded_on_a_full_disk_moves_nothing() {
        let place = Place::new(Some(b"as last written"));
        place.ledger.full.set(true);
        let landed = place.write(b"as last written");
        assert!(matches!(landed, Err(Unlanded::Failed(_))), "{landed:?}");
        assert!(place.remove(b"as last written").is_err());
        assert_eq!(place.read("note.md"), b"as last written");
        assert!(place.ledger.rows.borrow().is_empty());
        place.clean();
        // The witness: with room for the record, both land.
        place.ledger.full.set(false);
        place.write(b"as last written").unwrap();
        assert!(place.remove(b"from the server").unwrap());
        place.clean();
    }

    #[test]
    fn a_name_in_another_case_on_a_volume_that_ignores_case_is_the_same_file() {
        let place = Place::new(Some(b"as last written"));
        if !place.root.join("NOTE.MD").exists() {
            return;
        }
        let landed = land_at(
            &place.dir,
            place.guard(),
            Path::new("NOTE.md"),
            |file, _| file.write_all(b"from the server"),
            |found| found == Some(b"as last written".as_slice()),
        );
        assert!(landed.is_ok(), "{landed:?}");
        assert_eq!(place.read("note.md"), b"from the server");
        place.clean();
        let names: Vec<_> = std::fs::read_dir(&place.root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 1, "{names:?}");
    }

    #[test]
    fn publication_and_failed_temp_cleanup_follow_the_retained_parent() {
        for fail in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let base = temp.path().canonicalize().unwrap();
            let path = base.join("child");
            std::fs::create_dir(&path).unwrap();
            std::fs::write(path.join("note.md"), b"owned").unwrap();
            let directory = Directory::open(&path).unwrap();
            let ledger = Memory::default();
            let census = Census::default();
            let guard = Guard {
                aside: &directory,
                ledger: &ledger,
                beside: true,
                writers: &census,
            };
            let result = land_at(
                &directory,
                guard,
                Path::new("note.md"),
                |file, temporary| {
                    std::fs::rename(&path, base.join("original"))?;
                    std::fs::create_dir(&path)?;
                    std::fs::write(path.join("note.md"), b"replacement")?;
                    std::fs::write(path.join(temporary), b"replacement temporary")?;
                    file.write_all(b"published")?;
                    if fail {
                        return Err(io::Error::other("fixture stopped before publication"));
                    }
                    Ok(())
                },
                |found| found == Some(b"owned".as_slice()),
            );
            assert_eq!(result.is_err(), fail);
            assert!(ledger.rows.borrow().is_empty());
            ledger.settle(&directory, guard, now());
            assert!(reserved_left(&path).is_empty());
            assert!(reserved_left(&base.join("original")).is_empty());
            assert_eq!(std::fs::read(path.join("note.md")).unwrap(), b"replacement");
            let names = leftovers(&path);
            assert_eq!(names.len(), 1);
            assert_eq!(
                std::fs::read(path.join(&names[0])).unwrap(),
                b"replacement temporary"
            );
            assert!(leftovers(&base.join("original")).is_empty());
            assert_eq!(
                std::fs::read(base.join("original/note.md")).unwrap(),
                if fail {
                    b"owned".as_slice()
                } else {
                    b"published".as_slice()
                }
            );
        }
    }

    fn appending(path: &Path) -> File {
        std::fs::OpenOptions::new().append(true).open(path).unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn a_descriptor_held_open_for_writing_keeps_its_file_through_a_write() {
        use std::os::unix::fs::MetadataExt;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().canonicalize().unwrap().join("note.md");
        std::fs::write(&target, b"first half\n").unwrap();
        let mut writer = appending(&target);
        let _ = write(&target, b"from the server", |_| true);
        writer.write_all(b"second half\n").unwrap();
        assert_eq!(
            writer.metadata().unwrap().nlink(),
            1,
            "the file was unlinked"
        );
        assert_eq!(
            std::fs::read(&target).unwrap(),
            b"first half\nsecond half\n"
        );
        drop(writer);
        // Witness: once the program closes it, the write lands.
        write(&target, b"from the server", |_| true).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"from the server");
        assert!(leftovers(dir.path()).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_file_a_program_holds_open_for_writing_is_not_removed() {
        let place = Place::new(Some(b"as last written"));
        let writer = appending(&place.root.join("note.md"));
        let removed = place.remove(b"as last written");
        assert!(removed.as_ref().is_err_and(is_busy), "{removed:?}");
        assert_eq!(place.read("note.md"), b"as last written");
        drop(writer);
        place.census.fresh();
        assert!(place.remove(b"as last written").unwrap());
        assert!(!place.root.join("note.md").exists());
        place.clean();
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_file_written_through_a_descriptor_after_it_was_set_aside_goes_back_to_its_path() {
        let place = Place::new(Some(b"first half\n"));
        let mut writer = appending(&place.root.join("note.md"));
        {
            let _unknown = crate::fault::fail_on_this_thread("writers-unknown");
            place.write(b"first half\n").unwrap();
        }
        assert_eq!(place.read("note.md"), b"from the server");
        writer.write_all(b"second half\n").unwrap();
        drop(writer);
        let settled = place.ledger.settle(&place.dir, place.guard(), now());
        assert!(
            matches!(settled.as_slice(), [Settled::PutBack { .. }]),
            "{settled:?}"
        );
        assert_eq!(place.read("note.md"), b"first half\nsecond half\n");
        assert!(place.ledger.retained.borrow().is_empty());
        place.clean();
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_file_no_program_writes_to_is_deleted_at_once() {
        let place = Place::new(Some(b"as last written"));
        let _none = crate::fault::fail_on_this_thread("writers-none");
        place.write(b"as last written").unwrap();
        assert_eq!(place.read("note.md"), b"from the server");
        assert!(place.ledger.retained.borrow().is_empty());
        place.clean();
    }

    #[cfg(debug_assertions)]
    #[test]
    fn another_file_that_takes_the_reserved_name_before_the_deletion_is_kept() {
        let place = Place::new(Some(b"as last written"));
        let _none = crate::fault::fail_on_this_thread("writers-none");
        let _replace = crate::fault::fail_on_this_thread("replace-before-discard");
        place.write(b"as last written").unwrap();
        assert_eq!(place.read("note.md"), b"from the server");
        let left = reserved_left(&place.root);
        assert_eq!(left.len(), 1, "{left:?}");
        assert_eq!(place.read(&left[0]), b"another file\n");
        assert!(place.ledger.retained.borrow().is_empty());
        assert_eq!(place.ledger.kept.borrow().len(), 1);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_file_written_to_before_the_deletion_is_kept_not_deleted() {
        let place = Place::new(Some(b"as last written"));
        let _none = crate::fault::fail_on_this_thread("writers-none");
        let _write = crate::fault::fail_on_this_thread("write-before-discard");
        place.write(b"as last written").unwrap();
        let left = reserved_left(&place.root);
        assert_eq!(left.len(), 1, "{left:?}");
        assert_eq!(
            place.read(&left[0]),
            b"as last writtenwritten before the discard\n"
        );
        assert_eq!(place.ledger.retained.borrow().len(), 1);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_file_set_aside_unchanged_goes_once_no_program_holds_it_open() {
        let place = Place::new(Some(b"as last written"));
        let writer = appending(&place.root.join("note.md"));
        {
            let _unknown = crate::fault::fail_on_this_thread("writers-unknown");
            place.write(b"as last written").unwrap();
        }
        let settled = place.ledger.settle(&place.dir, place.guard(), now());
        assert!(
            matches!(
                settled.as_slice(),
                [Settled::Kept(Retained {
                    writers: Some(Writers::Open),
                    ..
                })]
            ),
            "{settled:?}"
        );
        assert_eq!(reserved_left(&place.root).len(), 1);
        drop(writer);
        let settled = place.ledger.settle(&place.dir, place.guard(), now());
        assert!(
            matches!(settled.as_slice(), [Settled::Discarded]),
            "{settled:?}"
        );
        assert_eq!(place.read("note.md"), b"from the server");
        place.clean();
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_file_set_aside_where_writers_are_unknown_goes_after_a_week_unchanged() {
        let place = Place::new(Some(b"as last written"));
        let _unknown = crate::fault::fail_on_this_thread("writers-unknown");
        place.write(b"as last written").unwrap();
        let at = now();
        for when in [at, at + RETAINED_FOR - 60] {
            let settled = place.ledger.settle(&place.dir, place.guard(), when);
            assert!(
                matches!(
                    settled.as_slice(),
                    [Settled::Kept(Retained {
                        writers: Some(Writers::Unknown),
                        ..
                    })]
                ),
                "{settled:?}"
            );
            assert_eq!(reserved_left(&place.root).len(), 1);
        }
        let settled = place
            .ledger
            .settle(&place.dir, place.guard(), at + RETAINED_FOR + 60);
        assert!(
            matches!(settled.as_slice(), [Settled::Discarded]),
            "{settled:?}"
        );
        assert!(reserved_left(&place.root).is_empty());
        place.clean();
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_file_set_aside_that_changed_after_a_newer_save_is_kept_beside_it() {
        let place = Place::new(Some(b"first half\n"));
        let mut writer = appending(&place.root.join("note.md"));
        let _unknown = crate::fault::fail_on_this_thread("writers-unknown");
        place.write(b"first half\n").unwrap();
        writer.write_all(b"second half\n").unwrap();
        std::fs::write(place.root.join("note.md"), b"saved by the person").unwrap();
        let settled = place.ledger.settle(&place.dir, place.guard(), now());
        assert!(
            matches!(settled.as_slice(), [Settled::Beside(_)]),
            "{settled:?}"
        );
        let beside = place.ledger.kept.borrow()[0].0.clone();
        assert!(!is_reserved(&beside), "{beside:?}");
        assert_eq!(
            place.read(&beside.to_string_lossy()),
            b"first half\nsecond half\n"
        );
        assert_eq!(place.read("note.md"), b"saved by the person");
        assert_eq!(place.ledger.kept.borrow().len(), 1);
        place.clean();
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_removed_file_written_after_it_was_set_aside_goes_back_to_its_path() {
        let place = Place::new(Some(b"first half\n"));
        let mut writer = appending(&place.root.join("note.md"));
        {
            let _unknown = crate::fault::fail_on_this_thread("writers-unknown");
            assert!(place.remove(b"first half\n").unwrap());
        }
        assert!(!place.root.join("note.md").exists());
        writer.write_all(b"second half\n").unwrap();
        let settled = place.ledger.settle(&place.dir, place.guard(), now());
        assert!(
            matches!(settled.as_slice(), [Settled::Restored]),
            "{settled:?}"
        );
        assert_eq!(place.read("note.md"), b"first half\nsecond half\n");
        drop(writer);
        place.clean();
    }

    #[test]
    fn a_save_with_no_free_numbered_name_stays_under_its_kept_name() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::write(root.join("Note.md"), b"another save").unwrap();
        for n in 2..2 + super::super::placement::NUMBERS_TRIED {
            std::fs::write(root.join(format!("Note ({n}).md")), b"").unwrap();
        }
        let handle = Directory::open(&root).unwrap();
        let ledger = Memory::default();
        let guard = Guard {
            aside: &handle,
            ledger: &ledger,
            beside: true,
            writers: &Census::default(),
        };
        let keep = |save: &str| {
            std::fs::write(root.join(save), b"the person's save").unwrap();
            keep_beside(&handle, guard, Path::new("Note.md"), Path::new(save)).unwrap()
        };

        let kept = keep(".marfa-save-1.tmp");
        assert_eq!(kept, Path::new(".marfa-save-1.tmp"));
        assert_eq!(
            std::fs::read(root.join(&kept)).unwrap(),
            b"the person's save"
        );
        assert_eq!(ledger.kept.borrow()[0].0, kept);

        // The witness: with one number free, the save moves there.
        std::fs::remove_file(root.join("Note (5000).md")).unwrap();
        assert_eq!(keep(".marfa-save-2.tmp"), Path::new("Note (5000).md"));
        assert_eq!(
            std::fs::read(root.join("Note (5000).md")).unwrap(),
            b"the person's save"
        );
    }
}
