use std::cell::Cell;
use std::io::Read;

use super::detached::{On, Volumes, beneath};
use super::{
    Directory, Duration, Flagged, HashMap, Lists, Metadata, Path, PathBuf, RefCell, STATE_DIR,
    SystemTime, identity, landing, lists, require_birth,
};

pub(super) fn captured_identities(
    paths: &[PathBuf],
    walked: &Walked,
) -> HashMap<PathBuf, identity::Identity> {
    identity::resolve(paths.iter().map(|path| {
        (
            path,
            walked
                .opened
                .get(path)
                .and_then(|capture| identity::of(&capture.metadata.borrow()))
                .or_else(|| walked.unread.get(path).copied()),
        )
    }))
}

pub(super) struct Unchanged {
    pub(super) hash: String,
    pub(super) identity: Option<String>,
}

#[derive(Default)]
pub(super) struct Walked {
    pub(super) files: Vec<PathBuf>,
    pub(super) opened: HashMap<PathBuf, Captured>,
    pub(super) unread: HashMap<PathBuf, identity::Identity>,
    pub(super) unchanged: HashMap<PathBuf, Unchanged>,
    pub(super) directories: Vec<Flagged>,
    // By path, why the walk could not list the directory.
    pub(super) unlisted: Vec<(String, String)>,
    pub(super) secrets: Vec<String>,
    pub(super) left: Vec<(WalkRoute, PathBuf)>,
    pub(super) kept: Vec<(WalkRoute, String)>,
    pub(super) kept_everywhere: bool,
    pub(super) crossed: bool,
    pub(super) volumes: Volumes,
}

impl Walked {
    pub(super) fn file_birth(&mut self, root: &Path, dir: &Path, birth: Option<u128>) -> bool {
        match require_birth(birth) {
            Ok(()) => true,
            Err(error) => {
                self.unread_file(root, dir, &error);
                false
            }
        }
    }

    pub(super) fn passed_over(&self, relative: &str) -> bool {
        self.holder(relative).is_some()
    }

    pub(super) fn holder(&self, relative: &str) -> Option<&Flagged> {
        self.directories
            .iter()
            .find(|dir| dir.path.is_empty() || beneath(relative, &dir.path))
    }

    fn unreadable(&mut self, root: &Path, dir: &Path, error: &std::io::Error) {
        let unlisted = self.unread_file(root, dir, error);
        self.unlisted.push(unlisted);
    }

    fn unread_file(&mut self, root: &Path, dir: &Path, error: &std::io::Error) -> (String, String) {
        let (flag, why, then) = if error.kind() == std::io::ErrorKind::NotFound {
            (
                "gone",
                "went away while the walk read it".to_string(),
                "so this pass journals no missing file",
            )
        } else {
            (
                "unreadable",
                format!("cannot be read ({error})"),
                "so the files bound in it are held",
            )
        };
        let path = identity::relative(root, dir).unwrap_or_default();
        if !self.directories.iter().any(|dir| dir.path == path) {
            self.directories.push(Flagged {
                path: path.clone(),
                flag,
                reason: format!("{why}, {then}"),
                item: None,
                over_limit: false,
            });
        }
        (path, why)
    }

    pub(super) fn incomplete(&self) -> bool {
        self.directories
            .iter()
            .any(|dir| matches!(dir.flag, "gone" | "unreadable"))
    }

    pub(super) fn met(&self) -> Option<Met> {
        if self.incomplete() {
            return None;
        }
        let unchanged = self
            .unchanged
            .values()
            .map(|file| file.identity.clone())
            .collect::<Option<Vec<_>>>()?;
        let opened = self
            .opened
            .values()
            .filter_map(|captured| identity::of(&captured.metadata.borrow()))
            .map(|found| found.key());
        // As `identity::resolve` does for the claim, a key two files share names neither.
        let mut seen: HashMap<String, bool> = HashMap::new();
        for key in opened.chain(unchanged) {
            seen.entry(key)
                .and_modify(|once| *once = false)
                .or_insert(true);
        }
        Some(Met(seen
            .into_iter()
            .filter_map(|(key, once)| once.then_some(key))
            .collect()))
    }
}

pub(super) struct Met(std::collections::HashSet<String>);

impl Met {
    pub(super) fn holds(&self, key: &str) -> bool {
        self.0.contains(key)
    }
}

#[cfg(unix)]
pub(super) fn is_loop(error: &std::io::Error) -> bool {
    error.raw_os_error() == Some(libc::ELOOP)
}

#[cfg(not(unix))]
pub(super) fn is_loop(_: &std::io::Error) -> bool {
    false
}

#[derive(Clone)]
pub(super) struct WalkRoute {
    pub(super) root: Directory,
    pub(super) steps: Vec<(std::ffi::OsString, Metadata)>,
}

impl WalkRoute {
    pub(super) fn open(&self) -> std::io::Result<Directory> {
        let mut directory = self.root.clone();
        for (name, expected) in &self.steps {
            directory = directory.child(Path::new(name), false)?;
            if !same_file(expected, &directory.metadata()?) {
                return Err(std::io::Error::other(
                    "walked directory identity cannot be confirmed",
                ));
            }
        }
        Ok(directory)
    }

    pub(super) fn child(
        &self,
        name: &std::ffi::OsStr,
        directory: &Directory,
    ) -> std::io::Result<Self> {
        let mut route = self.clone();
        let metadata = directory.metadata()?;
        require_birth(identity::born(&metadata))?;
        route.steps.push((name.to_owned(), metadata));
        Ok(route)
    }
}

#[cfg(unix)]
pub(super) fn same_file(left: &Metadata, right: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    left.dev() == right.dev()
        && left.ino() == right.ino()
        && same_birth(identity::born(left), identity::born(right))
}

pub(super) fn same_birth(left: Option<u128>, right: Option<u128>) -> bool {
    left.is_some_and(|birth| birth > 0) && left == right
}

#[cfg(not(unix))]
pub(super) fn same_file(_: &Metadata, _: &Metadata) -> bool {
    false
}

pub(super) struct Captured {
    route: WalkRoute,
    name: std::ffi::OsString,
    pub(super) metadata: RefCell<Metadata>,
    pub(super) looked: Cell<(SystemTime, SystemTime)>,
    pub(super) volume: super::state::Volume,
}

fn stat_timed(file: &std::fs::File) -> std::io::Result<(Metadata, (SystemTime, SystemTime))> {
    let before = SystemTime::now();
    let metadata = Metadata::of(file)?;
    Ok((metadata, (before, SystemTime::now())))
}

impl Captured {
    pub(super) fn open(&self) -> std::io::Result<std::fs::File> {
        let directory = self.route.open()?;
        let file = directory.capture_file(Path::new(&self.name))?;
        let (metadata, looked) = stat_timed(&file)?;
        require_birth(identity::born(&self.metadata.borrow()))?;
        require_birth(identity::born(&metadata))?;
        if !same_file(&self.metadata.borrow(), &metadata) {
            return Err(std::io::Error::other(
                "walked file identity cannot be confirmed",
            ));
        }
        *self.metadata.borrow_mut() = metadata;
        self.looked.set(looked);
        Ok(file)
    }

    /// Whether the file had changed within `settle` when it was last looked
    /// at. A pass goes on to wait on the server and on its own work after a
    /// read, so the clock at the decision would call a file still being
    /// written settled.
    pub(super) fn changed_within(&self, settle: Duration) -> bool {
        let (before, after) = self.looked.get();
        changed_at(&self.metadata.borrow())
            .is_some_and(|changed| within_settle(changed, before, after, settle))
    }

    pub(super) fn read_settled(
        &self,
        settle: Option<Duration>,
    ) -> std::io::Result<Option<Vec<u8>>> {
        #[cfg(test)]
        super::test_support::FILES_READ.with(|count| count.set(count.get() + 1));
        let mut file = self.open()?;
        if settle.is_some_and(|settle| self.changed_within(settle)) {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        #[cfg(debug_assertions)]
        crate::fault::hold(|| "folder-scan-read");
        Ok(Some(bytes))
    }

    pub(super) fn read(&self) -> std::io::Result<Vec<u8>> {
        Ok(self
            .read_settled(None)?
            .expect("a read without a settling interval never waits"))
    }
}

pub(super) fn walk(
    root: &Path,
    dir: &Path,
    directory: &Directory,
    lists: &Lists,
    walked: &mut Walked,
) {
    let route = WalkRoute {
        root: directory.clone(),
        steps: Vec::new(),
    };
    walk_at(
        (root, dir, directory, &route),
        &On::root(directory),
        lists,
        walked,
    );
}

fn walk_at(
    (root, dir, directory, route): (&Path, &Path, &Directory, &WalkRoute),
    on: &On,
    lists: &Lists,
    walked: &mut Walked,
) {
    if let Some(gone) = crate::fault::named("vanish-while-walking")
        && identity::relative(root, dir).is_ok_and(|relative| relative == gone)
    {
        let _ = std::fs::rename(dir, root.join(format!("{gone}.vanished")));
        return walked.unreadable(root, dir, &std::io::ErrorKind::NotFound.into());
    }
    let entries = match directory.entries() {
        Ok(entries) => entries,
        Err(error) => return walked.unreadable(root, dir, &error),
    };
    for name in entries {
        let path = dir.join(&name);
        let entry = Path::new(&name);
        let Ok(relative) = identity::relative(root, &path) else {
            continue;
        };
        #[cfg(debug_assertions)]
        if crate::fault::fails(|| format!("vanish-once-listed:{relative}")) {
            let _ = std::fs::remove_file(&path);
        }
        let kind = match directory.entry_kind(entry) {
            Ok(kind) => kind,
            Err(_)
                if !lists.enters(&relative)
                    && !lists.takes(&relative)
                    && !landing::is_reserved(&path) =>
            {
                continue;
            }
            Err(error) => {
                walked.unreadable(root, dir, &error);
                continue;
            }
        };
        if kind == crate::directory::FileType::Directory {
            if !lists.enters(&relative) {
                continue;
            }
            let child = match directory.child(entry, false) {
                Ok(child) => child,
                Err(error) => {
                    walked.unreadable(root, &path, &error);
                    continue;
                }
            };
            let within = on.enter(&child, &relative, &walked.volumes);
            walked.crossed |= within.volume != super::state::Volume::Own;
            if child
                .child(Path::new(STATE_DIR), false)
                .is_ok_and(|state| state.entry_identity(Path::new("core.sqlite")).is_ok())
            {
                continue;
            }
            if lists::is_package_at(&path, &child) {
                walked.directories.push(Flagged {
                    path: relative,
                    flag: "package",
                    reason: "is a package, which macOS opens as one thing, so the folder does not walk into it".into(),
                    item: None,
                    over_limit: false,
                });
            } else {
                match route.child(&name, &child) {
                    Ok(route) => walk_at((root, &path, &child, &route), &within, lists, walked),
                    Err(error) => walked.unreadable(root, &path, &error),
                }
            }
        } else if kind == crate::directory::FileType::RegularFile {
            take_file(
                (root, dir, directory, route),
                (&name, path, relative),
                on,
                lists,
                walked,
            );
        }
    }
}

pub(super) fn take_file(
    (root, dir, directory, route): (&Path, &Path, &Directory, &WalkRoute),
    (name, path, relative): (&std::ffi::OsString, PathBuf, String),
    on: &On,
    lists: &Lists,
    walked: &mut Walked,
) {
    let entry = Path::new(name);
    if landing::left_behind(&path) {
        walked.left.push((route.clone(), PathBuf::from(name)));
    } else if landing::is_reserved(&path) {
        walked.kept.push((route.clone(), relative));
    } else if lists.takes(&relative) {
        #[cfg(test)]
        super::test_support::FILES_CAPTURED.with(|count| count.set(count.get() + 1));
        match directory.capture_file(entry).and_then(|file| {
            let (metadata, looked) = stat_timed(&file)?;
            Ok(Captured {
                metadata: RefCell::new(metadata),
                looked: Cell::new(looked),
                route: route.clone(),
                name: name.clone(),
                volume: on.volume.clone(),
            })
        }) {
            Ok(captured) => {
                let born = identity::born(&captured.metadata.borrow());
                if walked.file_birth(root, dir, born) {
                    walked.opened.insert(path.clone(), captured);
                }
            }
            Err(error) => {
                if let Ok(Some((device, inode, born))) = directory.observed_identity(entry)
                    && let Some(identity) = identity::Identity::from_parts(device, inode, born)
                {
                    walked.unread.insert(path.clone(), identity);
                }
                walked.unread_file(root, dir, &error);
            }
        }
        walked.files.push(path);
    } else if lists.secret(&relative) {
        walked.secrets.push(relative);
    }
}

/// The status change time where the system keeps one, which an editor
/// restoring the modification time does not move back.
pub(super) fn changed_at(metadata: &std::fs::Metadata) -> Option<SystemTime> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        u64::try_from(metadata.ctime())
            .ok()
            .map(|seconds| {
                std::time::UNIX_EPOCH
                    + Duration::new(seconds, u32::try_from(metadata.ctime_nsec()).unwrap_or(0))
            })
            .or_else(|| metadata.modified().ok())
    }
    #[cfg(not(unix))]
    metadata.modified().ok()
}

/// Whether a file stamped `changed` had changed within `settle` of a stat made
/// between the clock readings `before` and `after`. Measuring from `before`
/// means a stall around the stat makes the file look newer, never older.
pub(super) fn within_settle(
    changed: SystemTime,
    before: SystemTime,
    after: SystemTime,
    settle: Duration,
) -> bool {
    match before.duration_since(changed) {
        Ok(since) => since < settle,
        // A stamp later than the stat is another clock's, such as a network
        // file system's; waiting for it could hold the file until they meet.
        Err(_) => changed <= after,
    }
}
