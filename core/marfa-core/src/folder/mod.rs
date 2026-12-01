mod answered;
mod beneath;
mod default_edges;
pub mod document;
pub mod edge_types;
mod elsewhere;
mod embeds;
mod every;
mod executable;
pub mod fields;
mod first;
mod forget;
mod form;
mod handover;
mod held;
pub mod identity;
mod landing;
mod lines;
pub mod lists;
mod made;
mod names;
mod paused;
pub(crate) mod placement;
mod preserve;
mod pull;
mod push;
mod refused;
mod relink;
mod removal;
mod retained;
mod scan;
mod scoped;
mod selective;
mod unmatched;
mod unsent;
mod usage;
pub use beneath::BeneathReport;
pub(crate) use first::waiting;
pub use first::{FirstSync, Synced};
pub(crate) use paused::paused;
pub use pull::{PullReport, copy_changed};
pub use removal::{Confirmed, Restored};
pub use retained::{KeptDiscarded, KeptFile};
mod health;
#[cfg(all(test, debug_assertions))]
mod probe;
pub mod registry;
pub mod settings;
pub(crate) mod settings_file;
mod status;
mod storage;
mod sync;
mod taking_back;
mod watch;
mod watch_record;
mod watched;
mod writers;
pub use every::{
    Every, EveryFolder, Followed, HANDED_OVER, MISSING, PAUSED, RETRY_HANDED, Unwatched, followed,
    follows, watch_every,
};
pub use forget::{
    Forgotten, ForgottenIn, NotRead, Remembered, Remembering, StillHeld, WaitingHold,
};
pub use handover::{HANDOVER_WAIT, held_by_another, not_handed_over};
pub use held::{HeldFile, Settle, Settled};
pub use status::{FileStatus, FirstSyncStatus, Paused, StatusReport};
pub use storage::StorageCause;
#[cfg(unix)]
pub use storage::user_home;
pub use sync::{Removal, SendReport, SyncReport};
pub use taking_back::TakeBack;
pub use unmatched::{Unmatched, UnmatchedRemoved};
pub use unsent::{UnsentChange, UnsentChanges, UnsentFile};
pub use watch::{
    RETRY_MOST, WatchEnd, WatchError, WatchEvent, WatchPass, credential_refused_said,
    instance_changed_said, is_instance_changed,
};
pub use watch_record::WatchRecord;
pub mod state;

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime};

use serde::Serialize;
use serde_json::{Map, Value};

use crate::directory::Directory;
use crate::directory::{Mode, OFlags};
use crate::drain::Cut;
use crate::error::CoreError;
use crate::http::REQUEST_LIMIT;
use crate::model::{BlockedReason, Draft, Edit, Item, ItemState, WriteKind};
use crate::{Core, Result, Server};
use marfa_rules::catalog::Catalog;
use std::io::{Read, Seek};

use crate::body::embed::{FILE_TYPE, bytes_of, carries_frontmatter, is_document};
use crate::body::resolve::{Names, Resolver};
use edge_types::EdgeTypes;
use elsewhere::{Among, Look, Lost, Peers};
use embeds::ATTACHMENT_EDGE;
pub use fields::{ID_FIELD, Uncarried, VERSION_FIELD};
use lines::{BoundFiles, EdgeWork};
use lists::{Lists, in_package};
use marfa_rules::names::{name_of, title_of};
pub use placement::PLACEMENT_EDGE;
use placement::{beside, cleaned, path_of, suited};
use pull::{Departing, PullPlan};
pub use registry::{REGISTRY_ENV, Registered, Registry};
use scan::{Missing, Sweep};

pub use settings::{FOLDER_TYPE, OutsideQuery, Settings};
pub use settings_file::SettingsFileReport;

pub const STATE_DIR: &str = ".marfa";

/// The window in which the other half of a rename can arrive.
pub const RENAME_GRACE: Duration = Duration::from_secs(5);

/// How long a quick pass leaves a file whose binding a sweep kept before it
/// looks in the other folders for it again. Looking walks them.
const KEPT_LOOK: Duration = Duration::from_secs(60);

pub const SETTINGS_FILE: &str = "folder.yaml";

/// The size past which a document is warned of, against what the server said
/// it takes, or else its default.
fn near(limit: Option<usize>) -> usize {
    limit.unwrap_or(REQUEST_LIMIT).saturating_mul(9) / 10
}

/// Each held as `encoding`, by the same binding an `unreadable` file is.
const NOT_UTF8: &str = "it is not UTF-8 text; saved as UTF-8, it is sent";
const HOLDS_NUL: &str = "it holds a NUL byte, as UTF-16 text does, so it is not read as text; saved as UTF-8 with no NUL, it is sent";

fn encoding(reason: &str) -> bool {
    reason == NOT_UTF8 || reason == HOLDS_NUL
}

/// UTF-8 holding no NUL, or why not: UTF-16 with no byte-order mark decodes
/// as UTF-8 where its letters are ASCII, each beside a NUL.
fn text_of(bytes: &[u8]) -> std::result::Result<&str, &'static str> {
    let text = std::str::from_utf8(bytes).map_err(|_| NOT_UTF8)?;
    if text.contains('\0') {
        return Err(HOLDS_NUL);
    }
    Ok(text)
}

/// The item id a file names for the claim, with `read` its document where
/// its text is readable. A document whose text is not still names its id by
/// its id line, which is ASCII.
fn id_named(path: &Path, bytes: &[u8], read: Option<&document::Document>) -> Option<String> {
    if !carries_frontmatter(path) {
        return None;
    }
    match read {
        Some(read) if read.unreadable.is_none() => read
            .front
            .get(ID_FIELD)
            .and_then(Value::as_str)
            .map(str::to_string),
        _ => document::id_line_of(bytes),
    }
}

/// Whether a file naming the item's id is its file: a file item's file is
/// its bytes, never a document naming it, and no hidden row is a file's
/// item.
fn named_by_its_file(item: &Item, catalog: &Catalog) -> bool {
    bytes_of(item, catalog).is_none() && !marfa_rules::folder::is_hidden(&item.r#type)
}

/// Each file's identity, where no other of `paths` shares it.
fn captured_identities(paths: &[PathBuf], walked: &Walked) -> HashMap<PathBuf, identity::Identity> {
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

/// Measured as the JSON string the text is sent in; a file item's bytes go up
/// outside the request.
fn near_limit(key: &str, text: &str, limit: Option<usize>) -> Option<Flagged> {
    if !is_document(Path::new(key)) || text.len().saturating_mul(6) < near(limit) {
        return None;
    }
    let size = serde_json::to_string(text).map_or(text.len(), |sent| sent.len());
    let most = limit.unwrap_or(REQUEST_LIMIT);
    // Where no limit is named a device sends the file, whatever its size
    // (`queue-and-verdicts/request-limit-unknown`).
    let past = if limit.is_some() {
        "a file past that stays here and is not sent"
    } else {
        "past that a server on its default size does not take it"
    };
    (size >= near(limit)).then(|| Flagged {
        path: key.to_string(),
        flag: "size",
        reason: format!(
            "is {size} bytes as it is sent, {}% of the {most} a request may carry; {past}",
            size.saturating_mul(100) / most
        ),
        item: None,
    })
}

pub struct Folder {
    root: PathBuf,
    root_dir: Directory,
    state_dir: Directory,
    store_mark: (u64, u64),
    /// Files this folder's pulls landed with an ordering flush only.
    unflushed: landing::Unflushed,
    /// What tells whether a program holds a file open for writing.
    writers: writers::Census,
    /// Whether the last settling kept a file a program held open for
    /// writing, which a watch at rest looks at again soon.
    writer_wait: AtomicBool,
    folder: String,
    core: Core,
    key: std::sync::Mutex<Option<placement::KeyRead>>,
    /// Placement writes whose give-way read failed in a watch, by queue id,
    /// and when.
    unread_give_ways: std::sync::Mutex<HashMap<String, std::time::Instant>>,
    /// When a sweep last looked in the other folders for a missing file whose
    /// binding it keeps, which a quick pass looks again after `KEPT_LOOK`.
    kept_looked: std::sync::Mutex<Option<std::time::Instant>>,
    /// Items whose refused placement is no longer withheld, which a narrow
    /// pull sends: nothing in the copy says that the key's grant came back.
    released: std::sync::Mutex<std::collections::BTreeSet<String>>,
    permissions: std::sync::OnceLock<bool>,
    /// Renames to follow a title that the file system refused, by item: the
    /// path the file kept and the one refused, not tried again while both
    /// stand, so a volume that refuses them is not asked at every pass.
    refused_renames: std::sync::Mutex<HashMap<String, (String, String)>>,
    /// Where the disk kept a watch's pull from writing, gathered while that
    /// pull runs.
    barred: std::sync::Mutex<Option<Barred>>,
    /// The status a watch's health observation last computed, with what it
    /// was computed from.
    health_status: std::sync::Mutex<Option<health::Computed>>,
    /// What the scans of this open last read of each file, by path.
    last_reads: std::sync::Mutex<HashMap<String, health::LastRead>>,
    /// What a watch's last quick pass found in the folder, which the next
    /// looks at the paths events named instead of walking again.
    inventory: std::sync::Mutex<Option<scoped::Inventory>>,
    /// Set by `allow_additions` for the next scan alone and never stored, so
    /// a scan that does not run leaves nothing for a later one to take.
    every_addition: std::sync::atomic::AtomicBool,
    /// How many directories a watch of this open could not register, as the
    /// watch last found them. Zero where no watch runs.
    unwatched: std::sync::atomic::AtomicUsize,
    /// Why the store this open found was refused, where the open replaced it.
    replaced: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ScanReport {
    pub created: usize,
    pub updated: usize,
    pub renamed: usize,
    /// Files whose bytes are as they were and have no write waiting.
    pub unchanged: usize,
    /// Files whose bytes are as they were but whose item's create or edit
    /// the server has not answered yet.
    pub waiting: usize,
    pub missing: usize,
    pub deleted: usize,
    pub trashed: Vec<String>,
    pub moved_away: usize,
    pub unsure: Vec<Unsure>,
    pub registry: Option<String>,
    pub skipped: usize,
    /// Files whose bytes a watch left for a later pass, still changing:
    /// files that are not documents, and file items at a document name.
    pub settling: Vec<String>,
    /// Counted in `created` too.
    pub requeued: usize,
    pub lost: usize,
    pub flagged: Vec<Flagged>,
    pub embeds: Vec<Flagged>,
    pub unreached: usize,
    /// Bound files gone from their paths whose items a file the scan holds
    /// for its name, or does not send, carries, so kept.
    pub carried: usize,
    pub directories: Vec<Flagged>,
    pub secrets: Vec<String>,
    pub paused: usize,
    /// New files held back for confirmation, which `folders confirm` sends.
    pub paused_additions: usize,
    /// New files left on disk because the query would not hold them and the
    /// folder's `outside_query` is `hold`.
    pub held_outside: usize,
    pub warnings: Vec<Flagged>,
    /// Why the pass read nothing, where the folder's directory is gone.
    pub root_gone: Option<String>,
    /// Why links by name wait though the server answered, where they do: it
    /// refused a title lookup as a whole, naming none of its names, or has
    /// none. Said once for the folder, not for each file.
    pub lookup_refused: Option<String>,
    /// Whether the server answered a title lookup call in the pass. A watch
    /// takes the refusal it told earlier as lifted only on this, and keeps it
    /// where the pass made no call or a call failed with no answer.
    #[serde(skip)]
    pub lookup_answered: bool,
    /// Whether the pass read the whole folder and journaled each bound file
    /// it found under no name in it.
    #[serde(skip)]
    pub swept: bool,
}

impl ScanReport {
    /// The walk a quick pass handed its sweep to: what the quick pass sent
    /// is added, and the walk reports the rest.
    pub(super) fn absorb_quick(&mut self, quick: ScanReport) {
        self.created += quick.created;
        self.updated += quick.updated;
        self.renamed += quick.renamed;
        self.requeued += quick.requeued;
        self.flagged = merged_flagged(&self.flagged, &quick.flagged);
    }

    /// A rescan of the same sync: what it made is added, and what it holds
    /// back is what it reports.
    pub(super) fn absorb_rescan(&mut self, later: ScanReport) {
        self.created += later.created;
        self.updated += later.updated;
        self.renamed += later.renamed;
        self.requeued += later.requeued;
        self.flagged = merged_flagged(&self.flagged, &later.flagged);
        self.held_outside = later.held_outside;
        self.paused_additions = later.paused_additions;
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Unsure {
    pub path: String,
    pub reason: String,
}

/// The flag of a file whose folder default edge was refused.
pub const DEFAULT_EDGE_REFUSED: &str = "default_edge_refused";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Flagged {
    pub path: String,
    pub flag: &'static str,
    pub reason: String,
    /// The item whose file this is, where a pull did not write it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
}

/// A scan's flagged files and then a pull's, each once: two items a pull did
/// not write at one path are two entries.
pub fn merged_flagged<'a>(
    scan: &[Flagged],
    pull: impl IntoIterator<Item = &'a Flagged>,
) -> Vec<Flagged> {
    let mut flagged = scan.to_vec();
    for file in pull {
        if !flagged
            .iter()
            .any(|seen| seen.path == file.path && seen.item == file.item)
        {
            flagged.push(file.clone());
        }
    }
    flagged
}

impl Flagged {
    /// A folder default edge refused: the file itself is sent and in step.
    pub fn default_edge_refused(path: &str, reason: impl Into<String>) -> Flagged {
        Flagged {
            path: path.to_string(),
            flag: DEFAULT_EDGE_REFUSED,
            reason: reason.into(),
            item: None,
        }
    }

    fn of(path: &str, held: &str) -> Flagged {
        let (flag, reason) = if let Some(reason) = held.strip_prefix(state::UNREADABLE) {
            (
                if encoding(reason) {
                    "encoding"
                } else {
                    "unreadable"
                },
                reason,
            )
        } else if let Some(reason) = held
            .strip_prefix(state::EDGES)
            .or_else(|| held.strip_prefix(state::EDGES_WAITING))
        {
            ("edges", reason)
        } else if let Some(words) = over_limit_words(held) {
            return Flagged {
                path: path.to_string(),
                flag: "refused",
                reason: format!("{OVER_LIMIT_SAID}{words}"),
                item: None,
            };
        } else {
            ("refused", held.strip_prefix(state::REFUSED).unwrap_or(held))
        };
        Flagged {
            path: path.to_string(),
            flag,
            reason: reason.to_string(),
            item: None,
        }
    }

    /// Whether this file is held for its size against what the server takes.
    fn over_limit(&self) -> bool {
        self.flag == "refused" && self.reason.starts_with(OVER_LIMIT_SAID)
    }
}

impl Folder {
    /// The directory need not exist.
    /// Installs `renew` before binding makes its first server request.
    /// A refused or failed add takes back the directories and files it made,
    /// but for anything it put in a `.marfa` that already held a store, and
    /// leaves everything that was there before it. A refusal after the
    /// settings file is written leaves the one found there rewritten.
    /// Where another process holds the folder, asks it to let the folder go
    /// and waits up to `HANDOVER_WAIT`, as `open_asking` does.
    pub fn add(
        root: impl AsRef<Path>,
        folder: &str,
        server: Option<Server>,
        renew: Option<crate::http::Renew>,
    ) -> Result<Folder> {
        let server = server.ok_or(CoreError::NoServer)?;
        let root = registry::named(root.as_ref())?;
        let mut made = made::Made::default();
        let added = Folder::admit(root, folder, server, renew, &mut made);
        if added.is_err() {
            made.take_back();
        }
        added
    }

    /// Records in `made` what it makes, before it can fail.
    fn admit(
        root: PathBuf,
        folder: &str,
        server: Server,
        renew: Option<crate::http::Renew>,
        made: &mut made::Made,
    ) -> Result<Folder> {
        let root_dir =
            Directory::create_recorded(&root, &mut made.directories).map_err(|error| {
                registry::named(&root)
                    .err()
                    .unwrap_or_else(|| io_error(error))
            })?;
        admitted_root(&root_dir).map_err(io_error)?;
        crate::directory_vfs::DirectoryVfs::supported(root_dir.file())?;
        let state_dir = root_dir
            .child_recorded(Path::new(STATE_DIR), &mut made.directories)
            .map_err(io_error)?;
        swap_root(&root, "replace-root-before-store-open");
        let lock_there = state_dir
            .entry_kind(Path::new(crate::lock::DIRECTORY_LOCK))
            .is_ok();
        // An add over a folder a watch holds asks for it, as a command that
        // works a folder does.
        let lock = Arc::new(handover::claim_asking(
            &state_dir,
            &root,
            handover::HANDOVER_WAIT,
            true,
        )?);
        made.lock = Some(Arc::clone(&lock));
        made.holding(&state_dir, lock_there);
        let (core, replaced) = refused::opened(
            &state_dir,
            &root.join(STATE_DIR).join("core.sqlite"),
            Some(server),
            lock,
            true,
        )?;
        let mut added = Folder::bind(root, root_dir, state_dir, folder, working(core)?, renew)?;
        added.replaced = replaced;
        Ok(added)
    }

    fn bind(
        root: PathBuf,
        root_dir: Directory,
        state_dir: Directory,
        folder: &str,
        core: Core,
        renew: Option<crate::http::Renew>,
    ) -> Result<Folder> {
        if let Some(renew) = renew {
            core.renew_credential_with(renew);
        }
        let fresh = settings_file::bound(&core)?.is_none();
        if let Some(bound) = settings_file::bound(&core)?
            && bound != folder
        {
            return Err(CoreError::Invalid(format!(
                "{} already follows the folder {bound}; a directory follows one",
                root.display()
            )));
        }
        let added = Folder {
            root,
            root_dir,
            store_mark: state_dir
                .entry_identity(Path::new("core.sqlite"))
                .map_err(io_error)?,
            state_dir,
            unflushed: landing::Unflushed::default(),
            writers: writers::Census::default(),
            writer_wait: AtomicBool::new(false),
            folder: folder.to_string(),
            core,
            key: std::sync::Mutex::new(None),
            unread_give_ways: std::sync::Mutex::new(Default::default()),
            kept_looked: std::sync::Mutex::new(None),
            released: std::sync::Mutex::default(),
            permissions: std::sync::OnceLock::new(),
            refused_renames: std::sync::Mutex::new(HashMap::new()),
            barred: std::sync::Mutex::new(None),
            health_status: std::sync::Mutex::new(None),
            last_reads: std::sync::Mutex::default(),
            inventory: std::sync::Mutex::default(),
            every_addition: std::sync::atomic::AtomicBool::new(false),
            unwatched: std::sync::atomic::AtomicUsize::new(0),
            replaced: None,
        };
        let row = added.row_on_server()?;
        // The catalog the hydration would read, so a default type the
        // query does not hold is refused before anything is bound.
        {
            let catalog = added.core.http()?.catalog()?;
            let conn = added.core.conn()?;
            crate::store::replace_catalog(&conn, &catalog)?;
            Settings::of_wire(&row.item)?.check_types(&crate::catalog::load(&conn)?)?;
        }
        // A key that cannot place its files would lay the folder out on this
        // machine alone; a credential that is not a key is not asked.
        if let Some(key) = added.core.http()?.current_key()?
            && !placement::places(&key)
        {
            return Err(CoreError::Forbidden {
                server: None,
                code: "edge_type_not_permitted".into(),
                message: format!(
                    "this key cannot write the {PLACEMENT_EDGE} edges that say where each file sits, so the folder cannot place its files: it needs `edge.{PLACEMENT_EDGE}:write`"
                ),
            });
        }
        settings_file::bind(&added.core, folder)?;
        // Only a store made now has never synced: one added again over its
        // own state keeps what it was asked. Either way the first scan reads
        // its embeds again, since a pull records the documents it writes as
        // read, and their embeds may predate the rule.
        if fresh {
            added.wait_for_confirmation()?;
        }
        if let settings_file::Wrote::Failed(reason) =
            added.write_settings_file(&row.item.properties, row.item.version, None)?
        {
            return Err(CoreError::Store(reason));
        }
        // Unlisted, its moves would read as deletes to the others.
        if let Some(registry) = Registry::located() {
            let store = elsewhere::store_id(&added.core)?;
            registry.add(&added.root, &added.root_dir, folder, Some(&store))?;
            elsewhere::listed_in(&added.core, &registry);
        }
        Ok(added)
    }

    /// Refused with `ReadingHandle` at once where another process holds the
    /// folder.
    pub fn open(root: impl AsRef<Path>, server: Option<Server>) -> Result<Folder> {
        Folder::open_waiting(root.as_ref(), server, None)
    }

    /// `open`, but where another process holds the folder, asks it to let
    /// the folder go and waits up to `handover::HANDOVER_WAIT` for it. A
    /// watch lets go when asked; a watch must not ask, or two would take a
    /// folder from each other in turn.
    pub fn open_asking(root: impl AsRef<Path>, server: Option<Server>) -> Result<Folder> {
        Folder::open_waiting(root.as_ref(), server, Some(handover::HANDOVER_WAIT))
    }

    fn open_waiting(root: &Path, server: Option<Server>, wait: Option<Duration>) -> Result<Folder> {
        let opened = Folder::open_without_listing(reached(root)?, server, wait)?;
        // A lost registry is the scan's to notice before listing again.
        if let Some(registry) = Registry::located()
            && !elsewhere::lost(&opened.core, &registry)
        {
            let _ = opened.register();
        }
        if wait.is_some() {
            handover::hold_if_asked();
        }
        Ok(opened)
    }

    /// Opens `root` as given, without resolving it again or listing the
    /// folder found there. With a `wait`, asks the process holding it to let
    /// it go and waits that long.
    fn open_without_listing(
        root: PathBuf,
        server: Option<Server>,
        wait: Option<Duration>,
    ) -> Result<Folder> {
        let state = root.join(STATE_DIR);
        let root_dir = Directory::open(&root).map_err(|_| not_a_folder(&root))?;
        admitted_root(&root_dir).map_err(io_error)?;
        let state_dir = root_dir
            .child(Path::new(STATE_DIR), false)
            .map_err(|_| not_a_folder(&root))?;
        let store = state_dir
            .entry_identity(Path::new("core.sqlite"))
            .map_err(|_| not_a_folder(&root))?;
        let lock = match wait {
            None => Core::claim_directory(&state_dir)?,
            Some(wait) => {
                let lock = handover::claim_asking(&state_dir, &root, wait, false)?;
                // The holder may have removed the folder, or put another
                // store in its place, while this waited.
                if state_dir.entry_identity(Path::new("core.sqlite")).ok() != Some(store) {
                    return Err(not_a_folder(&root));
                }
                handover::hold_before_store();
                lock
            }
        };
        let (core, replaced) = refused::opened(
            &state_dir,
            &state.join("core.sqlite"),
            server,
            Arc::new(lock),
            false,
        )?;
        let core = working(core)?;
        let folder = settings_file::bound(&core)?.ok_or_else(|| not_a_folder(&root))?;
        Ok(Folder {
            root,
            root_dir,
            store_mark: state_dir
                .entry_identity(Path::new("core.sqlite"))
                .map_err(io_error)?,
            state_dir,
            unflushed: landing::Unflushed::default(),
            writers: writers::Census::default(),
            writer_wait: AtomicBool::new(false),
            folder,
            core,
            key: std::sync::Mutex::new(None),
            unread_give_ways: std::sync::Mutex::new(Default::default()),
            kept_looked: std::sync::Mutex::new(None),
            released: std::sync::Mutex::default(),
            permissions: std::sync::OnceLock::new(),
            refused_renames: std::sync::Mutex::new(HashMap::new()),
            barred: std::sync::Mutex::new(None),
            health_status: std::sync::Mutex::new(None),
            last_reads: std::sync::Mutex::default(),
            inventory: std::sync::Mutex::default(),
            every_addition: std::sync::atomic::AtomicBool::new(false),
            unwatched: std::sync::atomic::AtomicUsize::new(0),
            replaced,
        })
    }

    /// Why the store this open found was refused, where the open replaced
    /// it: another build of the core made it, and it held no write still to
    /// be sent and no answer the folder had yet to record
    /// (`folder-setup/refused-store-replaced`).
    pub fn replaced_store(&self) -> Option<&str> {
        self.replaced.as_deref()
    }

    /// Reads the store without claiming it, so it answers beside a running
    /// watch and never keeps one from starting.
    pub fn status_of(root: impl AsRef<Path>) -> Result<StatusReport> {
        let folder = Folder::reading(root.as_ref())?;
        let mut report = folder.status()?;
        report.sync_paused = folder.is_paused()?;
        report.unwatched = folder.observed_health().map_or(0, |observed| {
            observed
                .problems
                .iter()
                .filter(|problem| problem.code == health::Code::Unwatched)
                .map(|problem| problem.count)
                .sum()
        });
        Ok(report)
    }

    /// The folder at `root` with a store opened to read only.
    fn reading(root: &Path) -> Result<Folder> {
        let root = reached(root)?;
        let state = root.join(STATE_DIR);
        let root_dir = Directory::open(&root).map_err(|_| not_a_folder(&root))?;
        admitted_root(&root_dir).map_err(io_error)?;
        let state_dir = root_dir
            .child(Path::new(STATE_DIR), false)
            .map_err(|_| not_a_folder(&root))?;
        let core = Core::read_directory(&state_dir, &state.join("core.sqlite"))?;
        let folder = settings_file::bound(&core)?.ok_or_else(|| not_a_folder(&root))?;
        Ok(Folder {
            root,
            root_dir,
            store_mark: state_dir
                .entry_identity(Path::new("core.sqlite"))
                .map_err(io_error)?,
            state_dir,
            unflushed: landing::Unflushed::default(),
            writers: writers::Census::default(),
            writer_wait: AtomicBool::new(false),
            folder,
            core,
            key: std::sync::Mutex::new(None),
            unread_give_ways: std::sync::Mutex::new(Default::default()),
            kept_looked: std::sync::Mutex::new(None),
            released: std::sync::Mutex::default(),
            permissions: std::sync::OnceLock::new(),
            refused_renames: std::sync::Mutex::new(HashMap::new()),
            barred: std::sync::Mutex::new(None),
            health_status: std::sync::Mutex::new(None),
            last_reads: std::sync::Mutex::default(),
            inventory: std::sync::Mutex::default(),
            every_addition: std::sync::atomic::AtomicBool::new(false),
            unwatched: std::sync::atomic::AtomicUsize::new(0),
            replaced: None,
        })
    }

    /// Answers whether the directory was listed.
    pub fn forget(dir: impl AsRef<Path>) -> Result<bool> {
        match Registry::located() {
            Some(registry) => registry.unregister(dir.as_ref(), None),
            None => Ok(false),
        }
    }

    /// Answers what to report, and whether the registry was lost, which leaves
    /// this pass unable to tell a move.
    fn register(&self) -> (Option<String>, bool) {
        let Some(registry) = Registry::located() else {
            return (None, false);
        };
        let lost = elsewhere::lost(&self.core, &registry);
        let store = elsewhere::store_id(&self.core).ok();
        match registry.register(&self.root, &self.root_dir, &self.folder, store.as_deref()) {
            Ok(()) => {
                elsewhere::listed_in(&self.core, &registry);
                let said = lost.then(|| {
                    format!(
                        "the folder registry {} was gone, so no missing file is trashed this pass; it lists this folder again",
                        registry.path().display()
                    )
                });
                (said, lost)
            }
            Err(error) => (Some(error.to_string()), lost),
        }
    }

    /// Leaves the folder's files; refused while writes wait, unless the first
    /// sync still waits to be confirmed, or another instance answered at its
    /// server, which no write from it can reach, and its server does not now
    /// answer as the copy's own instance. Answers the writes that waited
    /// unsent there, and the files that hold changes the server never received.
    pub fn remove(self) -> Result<UnsentChanges> {
        // A first sync still waiting has sent nothing, so its queue holds
        // only what the scan read from files that stay.
        let waiting = if self.awaiting_confirmation()? {
            Vec::new()
        } else {
            crate::store::queued_writes(&*self.core.conn()?)?
                .into_iter()
                .filter(state::unsent)
                .collect()
        };
        let unsent = if self.another_instance_answers()? {
            UnsentChanges {
                writes: waiting.len(),
                files: self.unsent_files(&waiting)?,
            }
        } else if waiting.is_empty() {
            UnsentChanges::default()
        } else {
            return Err(CoreError::Invalid(format!(
                "{} has {} write(s) not yet sent; push it first, or they are lost with the folder",
                self.root.display(),
                waiting.len()
            )));
        };
        if let Some(registry) = Registry::located() {
            registry.unregister(&self.root, elsewhere::listed_store(&self.core).as_deref())?;
        }
        self.refuse_if_gone()?;
        let Folder {
            root,
            state_dir,
            core,
            ..
        } = self;
        drop(core);
        swap_root(&root, "replace-root-before-cleanup");
        state_dir.clear().map_err(|error| {
            CoreError::Store(format!(
                "cannot remove {}: {error}",
                root.join(STATE_DIR).display()
            ))
        })?;
        Ok(unsent)
    }

    /// Whether the copy's origin answers as another instance: asked of its
    /// root, and where the root cannot be asked, as the copy last recorded.
    fn another_instance_answers(&self) -> Result<bool> {
        let (recorded, origin) = {
            let conn = self.core.conn()?;
            (
                crate::store::another_instance_answered(&conn)?,
                crate::store::meta_get(&conn, crate::store::META_SERVER_ORIGIN)?,
            )
        };
        let Some(http) = recorded
            .then_some(origin)
            .flatten()
            .and_then(|origin| crate::http::Http::new(&origin, "").ok())
        else {
            return Ok(recorded);
        };
        Ok(
            match crate::catch_up::refuse_another_instance(&self.core, &http) {
                // Its own instance answered, which clears the record.
                Ok(_) => false,
                Err(CoreError::CopyExpired { reason, .. })
                    if reason == crate::http::INSTANCE_CHANGED =>
                {
                    true
                }
                Err(_) => crate::store::another_instance_answered(&*self.core.conn()?)?,
            },
        )
    }

    pub fn folder_id(&self) -> &str {
        &self.folder
    }

    /// Gives the copy's freed pages back to the disk where most of the file
    /// is free (`Core::reclaim_space`), unless any of `stops` is raised. What
    /// a watch tells of it; `None` where it did nothing or waits for a later
    /// round.
    pub(super) fn reclaim_space(
        &self,
        stops: &[&std::sync::atomic::AtomicBool],
    ) -> Option<WatchEvent> {
        let stopping = std::sync::atomic::AtomicBool::new(
            stops
                .iter()
                .any(|stop| stop.load(std::sync::atomic::Ordering::SeqCst)),
        );
        match self.core.reclaim_space(&stopping) {
            crate::reclaim::Reclaim::Reclaimed { from, to } => {
                Some(WatchEvent::Reclaimed { from, to })
            }
            crate::reclaim::Reclaim::Failed(error) => {
                Some(WatchEvent::ReclaimFailed(error.to_string()))
            }
            crate::reclaim::Reclaim::Nothing | crate::reclaim::Reclaim::Skipped => None,
        }
    }

    pub fn core(&self) -> &Core {
        &self.core
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Why the folder's directory is in cloud-synced or network storage, or
    /// `None` where it is not. Reads the file system, so it can wait on a
    /// mount that does not answer.
    pub fn storage_cause(&self) -> Option<StorageCause> {
        storage::storage_cause(&self.root)
    }

    /// Whether git tracks the folder's directory, meaning a git work tree's
    /// index holds a file in it. `false` where it cannot be told.
    pub fn git_tracked(&self) -> bool {
        storage::git_tracked(&self.root)
    }

    /// The path, from the folder's root, of the file bound to the item, if
    /// one is.
    pub fn file_of(&self, item_id: &str) -> Result<Option<String>> {
        Ok(state::bound_to_item(&*self.core.conn()?, item_id)?.map(|bound| bound.path))
    }

    /// Read from the copy, not the server.
    pub fn settings(&self) -> Result<Settings> {
        match self.core.get(&self.folder)? {
            Some(item) => {
                let settings = Settings::of(&item)?;
                settings.check_types(&crate::catalog::load(&*self.core.conn()?)?)?;
                Ok(settings)
            }
            // A copy that has not hydrated may not have the row yet, which
            // says nothing of what the key can read.
            None if !crate::store::hydrated(&*self.core.conn()?)? => {
                Err(CoreError::HydrationIncomplete)
            }
            None => Err(CoreError::Invalid(format!(
                "this folder's copy does not hold its settings, the {FOLDER_TYPE} {}; hydrate it again with a key holding `{FOLDER_TYPE}:read`",
                self.folder
            ))),
        }
    }

    fn row_on_server(&self) -> Result<crate::wire::WireItemWithMetadata> {
        let cannot_read = |server: Option<Box<crate::error::ServerAnswer>>| CoreError::Forbidden {
            server,
            code: "type_not_permitted".into(),
            message: format!(
                "this key cannot read {FOLDER_TYPE}, so the folder cannot follow its settings: it needs `{FOLDER_TYPE}:read`"
            ),
        };
        let http = self.core.http()?;
        let read = crate::catch_up::read_confirming(&self.core, http, |http| {
            crate::hydrate::read_with_edges_answered(http, &self.folder)
        })
        .map_err(|error| match error {
            CoreError::Forbidden { code, server, .. } if code == "type_not_permitted" => {
                cannot_read(server)
            }
            other => other,
        })?;
        let (row, _) = match read {
            crate::http::ByIdRead::Row(read) => read,
            crate::http::ByIdRead::Absent(gone) => {
                // The server answers a folder the key cannot read as no folder at
                // all, so the key's own map says which of the two this is.
                let message = match http.current_key()? {
                    Some(key) if !placement::reads(&key, FOLDER_TYPE) => {
                        return Err(cannot_read(gone));
                    }
                    Some(_) => format!(
                        "the server holds no folder {}; `folders create` makes one",
                        self.folder
                    ),
                    // A credential that is not a key cannot read its own map.
                    None => format!(
                        "the server holds no folder {} that this credential may read: it needs `{FOLDER_TYPE}:read`, or `folders create` makes one",
                        self.folder
                    ),
                };
                return Err(CoreError::NotFound {
                    server: gone,
                    code: "item_not_found".into(),
                    message,
                });
            }
        };
        Settings::read(
            &row.item.id,
            &row.item.r#type,
            &row.item.state,
            &row.item.properties,
        )?;
        Ok(row)
    }

    pub fn hydrate(&self) -> Result<crate::model::HydrateReport> {
        self.refuse_while_paused()?;
        self.hydrate_until(&crate::NEVER_STOPPED)
    }

    fn hydrate_until(&self, stop: &AtomicBool) -> Result<crate::model::HydrateReport> {
        let row = self.row_on_server()?;
        let settings = Settings::of_wire(&row.item)?;
        let fetched = self.core.http()?.catalog()?;
        let planning = crate::store::open_in_memory()?;
        crate::store::replace_catalog(&planning, &fetched)?;
        let edge_types = EdgeTypes::load(&planning)?;
        crate::store::pin(&*self.core.conn()?, &self.folder)?;
        let catalog = crate::catalog::load(&planning)?;
        let whole = whole_edge_types(&settings, &edge_types, &catalog);
        self.core.hydrate_sliced(
            &settings.slice_types(),
            settings.tier(),
            &whole,
            settings.copy_query()?.as_ref(),
            stop,
        )
    }

    /// `None` where the copy already answers for the slice the settings ask.
    pub fn resume(&self) -> Result<Option<crate::model::HydrateReport>> {
        self.resume_until(&crate::NEVER_STOPPED)
    }

    /// `resume`, ended with `Canceled` soon after `stop` is raised.
    fn resume_until(&self, stop: &AtomicBool) -> Result<Option<crate::model::HydrateReport>> {
        if crate::store::hydrated(&*self.core.conn()?)? && !self.slice_moved()? {
            return Ok(None);
        }
        self.hydrate_until(stop).map(Some)
    }

    /// Unreadable settings cannot request a watch refill.
    pub(super) fn refill_due(&self) -> Result<bool> {
        Ok(self.settings().is_ok()
            && crate::store::hydrated(&*self.core.conn()?)?
            && self.slice_moved()?)
    }

    /// Settings the copy cannot read count as moved, so the hydration that
    /// follows says why.
    fn slice_moved(&self) -> Result<bool> {
        let Ok(settings) = self.settings() else {
            return Ok(true);
        };
        let conn = self.core.conn()?;
        let Some((types, tier)) = crate::store::slice(&conn)? else {
            return Ok(true);
        };
        let held: HashSet<&str> = types.iter().map(String::as_str).collect();
        let asked_types = settings.slice_types();
        let asked: HashSet<&str> = asked_types.iter().map(String::as_str).collect();
        let Ok(edge_types) = EdgeTypes::load(&conn) else {
            return Ok(true);
        };
        let whole: HashSet<String> = crate::store::whole_edge_types(&conn)?.into_iter().collect();
        let wanted: HashSet<String> =
            whole_edge_types(&settings, &edge_types, &crate::catalog::load(&conn)?)
                .into_iter()
                .collect();
        let Ok(query) = settings.copy_query() else {
            return Ok(true);
        };
        Ok(held != asked
            || tier != settings.tier()
            || whole != wanted
            || crate::store::slice_query(&conn)? != query)
    }

    pub fn catch_up(&self) -> Result<CaughtUp> {
        match self.core.catch_up() {
            // Settings changed elsewhere can ask for another slice.
            Ok(report) if self.slice_moved()? => Ok(CaughtUp {
                caught_up: Some(report),
                hydrated: Some(self.hydrate()?),
            }),
            Ok(report) => Ok(CaughtUp {
                caught_up: Some(report),
                hydrated: None,
            }),
            Err(CoreError::CopyExpired { .. }) => Ok(CaughtUp {
                caught_up: None,
                hydrated: Some(self.hydrate()?),
            }),
            Err(error) => Err(error),
        }
    }

    fn walked(&self, lists: &Lists) -> Walked {
        let mut walked = Walked::default();
        walk(&self.root, &self.root, &self.root_dir, lists, &mut walked);
        walked.files.sort();
        walked
    }

    /// Whether a scan that can read every directory reaches a bound file at
    /// `path`, to read it, follow its move or journal it gone.
    fn reaches(&self, lists: &Lists, path: &str) -> bool {
        lists.takes(path) && !in_nested_folder(&self.root_dir, path)
    }

    fn writes_at(&self, lists: &Lists, path: &str) -> bool {
        self.not_writing_at(lists, path).is_none()
    }

    /// Why the folder does not write at `path`, where it does not.
    fn not_writing_at(&self, lists: &Lists, path: &str) -> Option<&'static str> {
        // The disk is read once: a link that went between two reads would
        // let a path past the lists.
        let barred = self.barred_on_disk(path);
        if barred != Some(LEADS_OUT) && !lists.takes(path) {
            return Some("the folder's lists do not take the path");
        }
        if let Some(why) = barred
            && let Ok(mut noted) = self.barred.lock()
            && let Some(noted) = noted.as_mut()
        {
            noted.insert(path.to_string(), why);
        }
        barred
    }

    /// Why what is on the disk keeps the folder from writing at `path`,
    /// whatever its lists take.
    fn barred_on_disk(&self, path: &str) -> Option<&'static str> {
        if !plainly_inside(&self.root_dir, path) {
            Some(LEADS_OUT)
        } else if in_package(&self.root_dir, path) {
            Some("the path is inside a package")
        } else if in_nested_folder(&self.root_dir, path) {
            Some("the path is inside another folder")
        } else {
            None
        }
    }

    /// Runs `pull` and answers with each path the disk kept it from writing
    /// at, and why.
    fn pull_noting<T>(&self, pull: impl FnOnce() -> T) -> (T, Barred) {
        let set = |noting: Option<Barred>| {
            std::mem::replace(
                &mut *self
                    .barred
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
                noting,
            )
        };
        set(Some(Barred::new()));
        let pulled = pull();
        (pulled, set(None).unwrap_or_default())
    }

    /// Whether the disk still keeps the folder from writing at each path, for
    /// the same reason. No scan tells when one of these goes, since a scan
    /// neither enters another folder nor follows a link.
    fn still_barred(&self, barred: &Barred) -> bool {
        barred
            .iter()
            .all(|(path, why)| self.barred_on_disk(path) == Some(*why))
    }
}

const LEADS_OUT: &str = "the path leads out of the folder";

/// Paths the disk kept a pull from writing at, and why.
pub(super) type Barred = BTreeMap<String, &'static str>;

fn swap_root(root: &Path, fault: &str) {
    if crate::fault::named(fault).is_some() {
        std::fs::rename(root, root.with_extension("original")).expect("fixture root rename");
        std::fs::rename(root.with_extension("replacement"), root)
            .expect("fixture replacement rename");
    }
}

fn io_error(error: std::io::Error) -> CoreError {
    CoreError::Io(error.to_string())
}

fn require_birth(birth: Option<u128>) -> std::io::Result<()> {
    if same_birth(birth, birth) {
        return Ok(());
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "folder identity requires a nonzero birth timestamp; use a filesystem that reports file and directory creation times",
    ))
}

fn admitted_root(directory: &Directory) -> std::io::Result<()> {
    let birth = match crate::fault::named("root-birth-time").as_deref() {
        Some("missing") => None,
        Some("zero") => Some(0),
        _ => identity::born(&directory.metadata()?),
    };
    require_birth(birth)
}

fn read_file(file: &std::fs::File) -> std::io::Result<Vec<u8>> {
    let mut file = file.try_clone()?;
    file.rewind()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The directory every command but an add and a removal works: a listed
/// folder at its listed path, refused where a link now stands in that path.
fn reached(dir: &Path) -> Result<PathBuf> {
    match registry::reach(dir)? {
        registry::Reached::Listed(entry) => match registry::linked_listing(&entry.dir) {
            Some(refused) => Err(refused),
            None => Ok(entry.dir),
        },
        registry::Reached::Unlisted(root) => Ok(root),
    }
}

/// A root that became a link since it was named is refused by the open with
/// the system's own error; the walk names the link instead.
fn not_a_folder(root: &Path) -> CoreError {
    registry::named(root).err().unwrap_or_else(|| {
        CoreError::Invalid(format!(
            "{} is not a folder; `folders add` makes one",
            root.display()
        ))
    })
}

/// One process works a folder at a time: every working path starts from a
/// `Folder` this makes, so a second opener is refused before it reads or
/// writes a file, a binding or the server.
fn working(core: Core) -> Result<Core> {
    core.lock.refuse_unless_writer()?;
    Ok(core)
}

/// The volume `directory` is on.
#[cfg(unix)]
fn device(directory: &Directory) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    let metadata = directory.metadata().ok()?;
    #[cfg(test)]
    if FOREIGN_VOLUME.with(|foreign| foreign.borrow().contains(&metadata.ino())) {
        return Some(metadata.dev() ^ 1);
    }
    Some(metadata.dev())
}

#[cfg(not(unix))]
fn device(_: &Directory) -> Option<u64> {
    None
}

// Directories, by inode, that a test has the folder see on another volume.
#[cfg(all(test, unix))]
thread_local! {
    static FOREIGN_VOLUME: std::cell::RefCell<Vec<u64>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn in_nested_folder(root: &Directory, relative: &str) -> bool {
    let mut directory = root.clone();
    let mut names = relative.split('/').peekable();
    while let Some(name) = names.next() {
        if names.peek().is_none() {
            break;
        }
        let Ok(child) = directory.child(Path::new(name), false) else {
            return false;
        };
        if child
            .child(Path::new(STATE_DIR), false)
            .is_ok_and(|state| state.entry_identity(Path::new("core.sqlite")).is_ok())
        {
            return true;
        }
        directory = child;
    }
    false
}

/// A path's directory and name, with where a guarded write or removal there
/// keeps a file it moves out of the path, and the rows that record it.
struct Guarded<'a> {
    directory: Directory,
    name: std::ffi::OsString,
    aside: Directory,
    rows: Rows<'a>,
    writers: &'a writers::Census,
}

impl Guarded<'_> {
    fn guard(&self) -> landing::Guard<'_> {
        landing::Guard {
            aside: &self.aside,
            ledger: &self.rows,
            beside: !in_state(&self.rows.dir),
            writers: self.writers,
        }
    }
}

/// Whether `dir`, a row's directory, is in the folder's state, which the
/// folder clears, so nothing is kept beside a file there.
fn in_state(dir: &str) -> bool {
    Path::new(dir).starts_with(STATE_DIR)
}

/// Records displacements in the folder's state, and the files kept for the
/// folder's next report.
struct Rows<'a> {
    conn: &'a rusqlite::Connection,
    dir: String,
    dir_at: (u64, u64),
    aside: String,
    aside_at: (u64, u64),
    /// Where a settled row's directory moved within the folder: the binding
    /// at its recorded path takes the file now at its path there.
    follow: Option<Follow<'a>>,
}

/// A binding's path, recorded before its directory moved, and the directory
/// and name its file now has.
struct Follow<'a> {
    from: String,
    dir: &'a Directory,
    name: &'a Path,
}

impl Rows<'_> {
    /// Clears `displacement`'s row and moves its binding to the file now at
    /// its path, in one transaction, so a stop between them leaves neither.
    fn clear_following(
        &self,
        displacement: &landing::Displacement,
        follow: &Follow<'_>,
    ) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        if let Some(bound) = state::bound_at(&tx, &follow.from)? {
            follow_binding(&tx, bound, follow)?;
        }
        state::clear_displaced(&tx, &displacement.id)?;
        tx.commit()?;
        Ok(())
    }
}

/// `bound`, whose file is now at `follow`'s path: a write cut off before
/// its bytes were recorded as landed settles against that file, and what
/// stays bound takes that file's identity, so a scan follows it there as it
/// follows any moved file.
fn follow_binding(
    conn: &rusqlite::Connection,
    bound: state::Bound,
    follow: &Follow<'_>,
) -> Result<()> {
    let io = |error: std::io::Error| CoreError::Io(error.to_string());
    let file = match follow
        .dir
        .open_file(follow.name, OFlags::RDONLY, Mode::empty())
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(io(error)),
    };
    let metadata = file.metadata().map_err(io)?;
    let item_id = bound.item_id.clone();
    let settled = match bound.writes.landing.clone() {
        None => Some(bound),
        Some(landing) => {
            let mut bytes = Vec::new();
            (&file).read_to_end(&mut bytes).map_err(io)?;
            if state::hash(&bytes) == bound.content_hash {
                let mut landed = bound;
                landed.writes.landing = None;
                Some(landed)
            } else {
                landing.before.map(|before| *before)
            }
        }
    };
    match settled {
        Some(settled) => state::bind(
            conn,
            &state::Bound {
                path: follow.from.clone(),
                identity: identity::unshared(&metadata).map(|found| found.key()),
                ..settled
            },
        ),
        None => {
            state::unbind(conn, &follow.from)?;
            state::journal_clear(conn, &follow.from, &item_id)
        }
    }
}

impl landing::Ledger for Rows<'_> {
    fn record(&self, displacement: &landing::Displacement) -> std::io::Result<()> {
        state::set_displaced(
            self.conn,
            &state::Displaced {
                dir: self.dir.clone(),
                dir_at: self.dir_at,
                aside: self.aside.clone(),
                aside_at: self.aside_at,
                displacement: displacement.clone(),
            },
        )
        .map_err(|error| std::io::Error::other(error.to_string()))
    }

    fn clear(&self, displacement: &landing::Displacement) {
        // A row left is settled again at the next pass, and finds nothing.
        let _ = match &self.follow {
            Some(follow) => self.clear_following(displacement, follow),
            None => state::clear_displaced(self.conn, &displacement.id),
        };
    }

    fn retain(&self, retained: &landing::Retained) -> std::io::Result<()> {
        state::set_retained(
            self.conn,
            &state::Retained {
                dir: self.dir.clone(),
                dir_at: self.dir_at,
                aside: self.aside.clone(),
                aside_at: self.aside_at,
                retained: retained.clone(),
            },
        )
        .map_err(|error| std::io::Error::other(error.to_string()))
    }

    fn discarding(
        &self,
        retained: &landing::Retained,
        private: &Path,
        mark: landing::Mark<'_>,
    ) -> std::io::Result<()> {
        let discarding = state::Discarding {
            id: retained.id.clone(),
            aside: self.aside.clone(),
            kept: retained.kept.clone(),
            private: private.to_string_lossy().into_owned(),
            from: joined(&self.dir, &retained.target),
            left: None,
        };
        state::mark_discarding(self.conn, discarding, mark)
            .map_err(|error| std::io::Error::other(error.to_string()))
    }

    fn kept(&self, name: &Path, aside: bool, reason: String) {
        // The file is kept whether or not the report can name it.
        let _ = state::put_kept(
            self.conn,
            &joined(
                if aside { &self.aside } else { &self.dir },
                &name.to_string_lossy(),
            ),
            &reason,
        );
    }
}

/// Whether `path`, relative to the root, has the file name `name`.
fn named_as(path: &str, name: &str) -> bool {
    Path::new(path).file_name() == Some(std::ffi::OsStr::new(name))
}

fn joined(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

/// Settles `row` in `dir` and `aside`, each with where it now is. Where
/// `dir` is not where the row recorded it, the binding at the row's path
/// follows the file to `dir`.
fn settle_row(
    conn: &rusqlite::Connection,
    row: &state::Displaced,
    (dir, dir_place): (&Directory, &str),
    (aside, aside_place): (&Directory, &str),
    root_device: Option<u64>,
    writers: &writers::Census,
) -> Result<()> {
    let target = Path::new(&row.displacement.target);
    let rows = Rows {
        conn,
        dir: dir_place.to_string(),
        dir_at: row.dir_at,
        aside: aside_place.to_string(),
        aside_at: row.aside_at,
        // An absolute `dir` is another folder's, with no binding here to follow.
        follow: (dir_place != row.dir && !Path::new(&row.dir).is_absolute()).then(|| Follow {
            from: joined(&row.dir, &row.displacement.target),
            dir,
            name: target,
        }),
    };
    let guard = landing::Guard {
        aside,
        ledger: &rows,
        beside: !in_state(dir_place),
        writers,
    };
    let displacement = remounted(row, dir, root_device);
    if let Err(error) = landing::settle(dir, guard, &displacement) {
        state::put_kept(
            conn,
            &joined(aside_place, &row.displacement.kept),
            &format!("Marfa moved it aside and could not put it back: {error}"),
        )?;
    }
    Ok(())
}

/// Whether `found`, a directory's device and inode, is the directory
/// `recorded` names. A volume mounted again has another device number, so
/// where the root's is not the one recorded, the inode alone decides.
fn same_directory(found: (u64, u64), recorded: (u64, u64), root_device: Option<u64>) -> bool {
    found.1 == recorded.1 && (found.0 == recorded.0 || root_device != Some(recorded.0))
}

/// `row`'s displacement with the files it names on `dir`'s device, where the
/// volume was mounted again since the row was recorded.
fn remounted(
    row: &state::Displaced,
    dir: &Directory,
    root_device: Option<u64>,
) -> landing::Displacement {
    let mut displacement = row.displacement.clone();
    let recorded = row.dir_at.0;
    if root_device == Some(recorded) {
        return displacement;
    }
    let Ok(now) = dir.metadata().map(|found| landing::identity(&found).0) else {
        return displacement;
    };
    for object in std::iter::once(&mut displacement.read)
        .chain(displacement.ours.as_mut().map(|(_, ours)| ours))
    {
        if object.device == recorded {
            object.device = now;
        }
    }
    displacement
}

impl Folder {
    /// Writes a file into the folder, through `inside`, which every write
    /// and every rename into the folder passes: refused where the folder's
    /// directory is gone, so a pull never makes it anew. A file it replaces
    /// is recorded in `conn` while it is out of its path.
    fn land(
        &self,
        conn: &rusqlite::Connection,
        path: &Path,
        fill: impl FnOnce(&mut std::fs::File, &Path) -> std::io::Result<()>,
        still: impl FnOnce(Option<&[u8]>) -> bool,
    ) -> std::result::Result<std::fs::Metadata, landing::Unlanded> {
        if let Some(gone) = self.root_gone() {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, gone).into());
        }
        let place = self.guarded(conn, path, true)?;
        swap_root(&self.root, "replace-root-before-publication");
        landing::land_at(
            &place.directory,
            place.guard(),
            Path::new(&place.name),
            fill,
            still,
        )
    }

    /// `land`, for a pull's bulk of files: each only ordered before what is
    /// written after it, and made durable by [`Folder::flush_landed`], which
    /// the pull ends with. Ordering is enough only where the file and the
    /// store that records it share a volume; elsewhere it lands in full.
    fn land_ordered(
        &self,
        conn: &rusqlite::Connection,
        path: &Path,
        fill: impl FnOnce(&mut std::fs::File, &Path) -> std::io::Result<()>,
        still: impl FnOnce(Option<&[u8]>) -> bool,
    ) -> std::result::Result<std::fs::Metadata, landing::Unlanded> {
        if let Some(gone) = self.root_gone() {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, gone).into());
        }
        let place = self.guarded(conn, path, true)?;
        swap_root(&self.root, "replace-root-before-publication");
        let name = Path::new(&place.name);
        if self.on_one_volume(&place.directory) {
            landing::land_ordered_at(
                &place.directory,
                place.guard(),
                &self.unflushed,
                name,
                fill,
                still,
            )
        } else {
            landing::land_at(&place.directory, place.guard(), name, fill, still)
        }
    }

    /// Where `path` is, with what a guarded write or removal there keeps a
    /// file it moves out of the path by: a file in the folder's state is
    /// kept in the root, which the state's clearing never reaches.
    fn guarded<'a>(
        &'a self,
        conn: &'a rusqlite::Connection,
        path: &Path,
        create: bool,
    ) -> std::io::Result<Guarded<'a>> {
        let relative = path
            .strip_prefix(&self.root)
            .map_err(|_| std::io::Error::other("path outside folder"))?;
        let (directory, name) = self.location(path, create)?;
        let dir = relative
            .parent()
            .map(|parent| parent.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (aside, aside_place) = if relative.starts_with(STATE_DIR) {
            (self.root_dir.clone(), String::new())
        } else {
            (directory.clone(), dir.clone())
        };
        Ok(Guarded {
            rows: Rows {
                conn,
                dir,
                dir_at: landing::identity(&directory.metadata()?),
                aside: aside_place,
                aside_at: landing::identity(&aside.metadata()?),
                follow: None,
            },
            directory,
            name,
            aside,
            writers: &self.writers,
        })
    }

    /// A replacement at the recorded path counts as a missing directory.
    fn displaced_dir(&self, place: &str, at: (u64, u64)) -> std::io::Result<Directory> {
        let directory = self.place_dir(place)?;
        if !same_directory(
            landing::identity(&directory.metadata()?),
            at,
            device(&self.root_dir),
        ) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "another directory has its name",
            ));
        }
        Ok(directory)
    }

    /// Opens the recorded path without checking the directory's identity.
    fn place_dir(&self, place: &str) -> std::io::Result<Directory> {
        let place = Path::new(place);
        Ok(if place.is_absolute() {
            Directory::open(place)?
        } else if place.as_os_str().is_empty() {
            self.root_dir.clone()
        } else if let Ok(below) = place.strip_prefix(STATE_DIR) {
            if below.as_os_str().is_empty() {
                self.state_dir.clone()
            } else {
                self.state_dir.child(below, false)?
            }
        } else {
            self.root_dir.child(place, false)?
        })
    }

    /// Whether `row`'s directory, or the one its reserved names are in, is
    /// not where the row recorded it: moved, gone or replaced.
    fn displaced_away(&self, row: &state::Displaced) -> bool {
        self.displaced_dir(&row.dir, row.dir_at)
            .and_then(|_| self.displaced_dir(&row.aside, row.aside_at))
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    }

    /// The bound paths of rows whose directory is not where it was, whose
    /// write a crash cut off is settled only once the row settles, against
    /// the file wherever its directory went.
    fn displaced_paths(&self) -> Result<HashSet<String>> {
        Ok(state::displaced(&*self.core.conn()?)?
            .into_iter()
            .flatten()
            .filter(|row| !Path::new(&row.dir).is_absolute() && self.displaced_away(row))
            .map(|row| joined(&row.dir, &row.displacement.target))
            .collect())
    }

    /// Settles the bindings a crash left before a write's bytes landed,
    /// except where the write's row waits for its directory.
    fn settle_landings(&self) -> Result<()> {
        let waiting = self.displaced_paths()?;
        state::settle_landings(&*self.core.conn()?, &self.root_dir, &waiting)
    }

    /// Settles every file a write or a removal moved out of its path and a
    /// run that stopped did not settle, before anything sweeps or binds. A
    /// row whose directory is not where it was stays, for a walk to find.
    fn settle_displaced(&self) -> Result<()> {
        let conn = self.core.conn()?;
        let root_device = device(&self.root_dir);
        for row in state::displaced(&conn)? {
            let row = match row {
                Ok(row) => row,
                // What it moved stays under its reserved name, which every
                // scan reports.
                Err(id) => {
                    state::clear_displaced(&conn, &id)?;
                    continue;
                }
            };
            match self
                .displaced_dir(&row.dir, row.dir_at)
                .and_then(|dir| Ok((dir, self.displaced_dir(&row.aside, row.aside_at)?)))
            {
                Ok((dir, aside)) => settle_row(
                    &conn,
                    &row,
                    (&dir, &row.dir),
                    (&aside, &row.aside),
                    root_device,
                    &self.writers,
                )?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => state::put_kept(
                    &conn,
                    &joined(&row.aside, &row.displacement.kept),
                    &format!("Marfa moved it aside and cannot reach it to put it back: {error}"),
                )?,
            }
        }
        Ok(())
    }

    /// Settles each row whose reserved name the walk met in a directory
    /// that moved within the folder, there: of the files the walk met under
    /// that name, the one in the row's own directory. Answers whether any
    /// settled.
    fn settle_found(&self, kept: &[(WalkRoute, String)]) -> Result<bool> {
        let conn = self.core.conn()?;
        let root_device = device(&self.root_dir);
        let mut settled = false;
        for row in state::displaced(&conn)?.into_iter().flatten() {
            if row.dir != row.aside || self.displaced_dir(&row.aside, row.aside_at).is_ok() {
                continue;
            }
            let found = kept
                .iter()
                .filter(|(_, path)| named_as(path, &row.displacement.kept))
                .find_map(|(route, path)| {
                    let dir = route.open().ok()?;
                    let at = landing::identity(&dir.metadata().ok()?);
                    same_directory(at, row.aside_at, root_device).then_some((dir, path))
                });
            let Some((dir, path)) = found else {
                continue;
            };
            let place = Path::new(path)
                .parent()
                .map(|parent| parent.to_string_lossy().into_owned())
                .unwrap_or_default();
            settle_row(
                &conn,
                &row,
                (&dir, &place),
                (&dir, &place),
                root_device,
                &self.writers,
            )?;
            settled = true;
        }
        Ok(settled)
    }

    /// Each file a row holds under its reserved name in a directory that is
    /// not where it was, and that the walk did not meet: one the walk met is
    /// reported where it met it.
    fn unsettled(&self, walked: &[(WalkRoute, String)]) -> Result<Vec<(String, Flagged)>> {
        let conn = self.core.conn()?;
        Ok(state::displaced(&conn)?
            .into_iter()
            .flatten()
            .filter(|row| {
                self.displaced_away(row)
                    && !walked
                        .iter()
                        .any(|(_, path)| named_as(path, &row.displacement.kept))
            })
            .map(|row| {
                (
                    row.displacement.id.clone(),
                    Flagged {
                        path: joined(&row.aside, &row.displacement.kept),
                        flag: "kept",
                        reason: format!(
                            "Marfa moved {} here while it wrote or removed it, and this directory is no longer in the folder, so Marfa cannot put it back; the file stays under this name wherever the directory now is",
                            joined(&row.dir, &row.displacement.target)
                        ),
                        item: None,
                    },
                )
            })
            .collect())
    }

    /// Ends each row whose directory a complete walk of the whole folder
    /// did not find, nor its reserved name. Its file joins the files kept
    /// since the last report in the same step, so a pass that ends before it
    /// reports still leaves the report to the next one.
    fn clear_unfound(&self, walked: &[(WalkRoute, String)]) -> Result<()> {
        let unfound = self.unsettled(walked)?;
        if unfound.is_empty() {
            return Ok(());
        }
        let conn = self.core.conn()?;
        let tx = conn.unchecked_transaction()?;
        for (id, flagged) in &unfound {
            state::put_kept(&tx, &flagged.path, &flagged.reason)?;
            state::clear_displaced(&tx, id)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// What a pass reports kept: what was kept since the last report,
    /// including each row's file a pass ended unfound, and each file the walk
    /// met under a reserved name, each path once.
    fn kept_report(&self, walked: &[(WalkRoute, String)]) -> Result<Vec<Flagged>> {
        let mut report = self.take_kept()?;
        for flagged in self.walked_kept(walked) {
            if !report.iter().any(|kept| kept.path == flagged.path) {
                report.push(flagged);
            }
        }
        Ok(report)
    }

    /// Each file the walk met under a reserved name.
    fn walked_kept<'a>(
        &self,
        walked: &'a [(WalkRoute, String)],
    ) -> impl Iterator<Item = Flagged> + 'a {
        let mut retained = self.retained_reasons();
        walked.iter().map(move |(_, path)| Flagged {
            path: path.clone(),
            flag: "kept",
            reason: retained.remove(path).unwrap_or_else(|| "Marfa moved this file out of its path and could not tell whether it holds a change; check it, and delete it when it is not needed".into()),
            item: None,
        })
    }

    /// Why each file kept for a pass to settle is kept, by its path.
    fn retained_reasons(&self) -> HashMap<String, String> {
        let Ok(rows) = self.core.conn().and_then(|conn| state::retained(&conn)) else {
            return HashMap::new();
        };
        rows.into_iter()
            .map(|row| match row {
                Ok(row) => {
                    let retained = &row.retained;
                    (
                        joined(&row.aside, &retained.kept),
                        retained::retained_reason(&joined(&row.dir, &retained.target), retained),
                    )
                }
                Err(row) => (joined(&row.aside, &row.kept), retained::UNREAD.into()),
            })
            .collect()
    }

    /// The files kept since the last report, each once.
    fn take_kept(&self) -> Result<Vec<Flagged>> {
        Ok(state::take_kept(&*self.core.conn()?)?
            .into_iter()
            .map(|(path, reason)| Flagged {
                path,
                flag: "kept",
                reason,
                item: None,
            })
            .collect())
    }

    /// Whether `directory`, the folder's root, which the closing flush
    /// reaches, and the folder's store, which records the landing, are all
    /// on one volume. A mount can sit anywhere between them. Answers no where
    /// any cannot be read.
    fn on_one_volume(&self, directory: &Directory) -> bool {
        match (
            device(directory),
            device(&self.root_dir),
            device(&self.state_dir),
        ) {
            (Some(there), Some(root), Some(store)) => there == root && root == store,
            _ => false,
        }
    }

    /// Makes the files `land_ordered` wrote durable, before a run reports
    /// them written.
    pub(super) fn flush_landed(&self) -> std::io::Result<()> {
        self.unflushed.flush(&self.root_dir)
    }

    fn location(
        &self,
        path: &Path,
        create: bool,
    ) -> std::io::Result<(Directory, std::ffi::OsString)> {
        let relative = path
            .strip_prefix(&self.root)
            .map_err(|_| std::io::Error::other("path outside folder"))?;
        if let Ok(below) = relative.strip_prefix(STATE_DIR) {
            self.state_dir.parent(below, create)
        } else {
            self.root_dir.parent(relative, create)
        }
    }

    fn read(&self, path: impl AsRef<Path>) -> std::io::Result<Vec<u8>> {
        let (directory, name) = self.location(path.as_ref(), false)?;
        directory.read(Path::new(&name))
    }

    fn read_text(&self, path: impl AsRef<Path>) -> std::io::Result<String> {
        String::from_utf8(self.read(path)?)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
    }

    fn metadata(&self, path: impl AsRef<Path>) -> std::io::Result<std::fs::Metadata> {
        let (directory, name) = self.location(path.as_ref(), false)?;
        directory.entry_metadata(Path::new(&name))
    }

    fn exists(&self, path: impl AsRef<Path>) -> bool {
        self.location(path.as_ref(), false)
            .is_ok_and(|(directory, name)| directory.entry_kind(Path::new(&name)).is_ok())
    }

    /// Whether a regular file is at `path`, as the walk takes one: a directory
    /// or a symbolic link there is no file.
    fn is_file(&self, path: impl AsRef<Path>) -> bool {
        self.file_at(path.as_ref()).unwrap_or(false)
    }

    /// Whether a regular file is at `path`, as the walk takes one, or why the
    /// disk cannot say.
    fn file_at(&self, path: &Path) -> std::io::Result<bool> {
        let kind = self
            .location(path, false)
            .and_then(|(directory, name)| directory.entry_kind(Path::new(&name)));
        match kind {
            Ok(kind) => Ok(kind == crate::directory::FileType::RegularFile),
            // A parent replaced by a symbolic link is not walked into, so the
            // walk takes the path as absent; Linux says so as a loop.
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) || is_loop(&error) =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    fn remove_file(
        &self,
        conn: &rusqlite::Connection,
        path: &Path,
        still: impl FnOnce(&[u8]) -> bool,
    ) -> std::io::Result<bool> {
        let place = self.guarded(conn, path, false)?;
        landing::remove_at(
            &place.directory,
            place.guard(),
            Path::new(&place.name),
            still,
        )
    }

    fn inside(&self, dir: Option<&Path>) -> std::io::Result<()> {
        if let Some(gone) = self.root_gone() {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, gone));
        }
        if let Some(below) = dir.and_then(|dir| dir.strip_prefix(&self.root).ok()) {
            self.root_dir.child(below, true)?;
        }
        Ok(())
    }
}

impl Folder {
    /// `Some` with why where the folder's directory is not where this handle
    /// found it: moved, renamed, on a volume no longer mounted, or another
    /// directory put in its place. Every file would then read as deleted, so
    /// a pass reads and writes nothing until it is back.
    fn root_gone(&self) -> Option<String> {
        let unavailable = |path: &Path, error: std::io::Error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                format!(
                    "{} cannot be found, so nothing in the folder is read or written; restore the original directory and state to resume",
                    path.display()
                )
            } else {
                format!(
                    "{} cannot be checked ({error}), so nothing in the folder is read or written; check access and restore the original directory and state to resume",
                    path.display()
                )
            }
        };
        let same = |left: &Directory, right: &Directory| -> std::io::Result<bool> {
            let matches = left.same(right)?;
            if !matches {
                // A missing birth identity cannot establish replacement.
                require_birth(identity::born(&left.metadata()?))?;
                require_birth(identity::born(&right.metadata()?))?;
            }
            Ok(matches)
        };
        let current = match Directory::open(&self.root) {
            Ok(current) => current,
            Err(error) => return Some(unavailable(&self.root, error)),
        };
        match same(&self.root_dir, &current) {
            Ok(true) => {}
            Ok(false) => {
                return Some(format!(
                    "{} is no longer the directory this folder opened, so nothing in it is read or written; restore the original directory to resume",
                    self.root.display()
                ));
            }
            Err(error) => return Some(unavailable(&self.root, error)),
        }
        let state_path = self.root.join(STATE_DIR);
        let state = match current.child(Path::new(STATE_DIR), false) {
            Ok(state) => state,
            Err(error) => return Some(unavailable(&state_path, error)),
        };
        let state_matches = match same(&self.state_dir, &state) {
            Ok(matches) => matches,
            Err(error) => return Some(unavailable(&state_path, error)),
        };
        if state_matches {
            match state.entry_identity(Path::new("core.sqlite")) {
                Ok(mark) if mark == self.store_mark => return None,
                Ok(_) => {}
                Err(error) => return Some(unavailable(&state_path.join("core.sqlite"), error)),
            }
        }
        Some(format!(
            "{} is no longer the administrative state this folder opened, so nothing in the folder is read or written; restore the original state to resume",
            state_path.display()
        ))
    }

    /// For a command that has nothing to report a gone directory in.
    fn refuse_if_gone(&self) -> Result<()> {
        match self.root_gone() {
            Some(gone) => Err(CoreError::Invalid(gone)),
            None => Ok(()),
        }
    }
}

/// Held whole, since their other ends may lie outside the slice.
fn whole_edge_types(settings: &Settings, edge_types: &EdgeTypes, catalog: &Catalog) -> Vec<String> {
    let mut whole = edge_types.written_from_to();
    // `beneath` walks `parent-of` from rows the slice may not hold.
    if settings.query.beneath.is_some() {
        whole.push(crate::filter::PARENT_OF.into());
    }
    // A query of files alone holds no document to embed one.
    let documents = settings.names_every_type()
        || settings
            .types()
            .iter()
            .any(|named| !catalog.matches(FILE_TYPE, named.trim()));
    if documents && edge_types.get(ATTACHMENT_EDGE).is_some() {
        whole.push(ATTACHMENT_EDGE.into());
    }
    whole.sort();
    whole.dedup();
    whole
}

/// What a scan last read of a file that nothing since has touched.
struct Unchanged {
    hash: String,
    identity: Option<String>,
}

#[derive(Default)]
struct Walked {
    files: Vec<PathBuf>,
    opened: HashMap<PathBuf, Captured>,
    unread: HashMap<PathBuf, identity::Identity>,
    /// Files a status trusts to stand as a scan last read them, which a quick
    /// pass that heard no event for them leaves unlooked at.
    unchanged: HashMap<PathBuf, Unchanged>,
    directories: Vec<Flagged>,
    /// Why part of a directory went unlisted, unlike a listed file left unread.
    unlisted: Option<String>,
    secrets: Vec<String>,
    /// Files a crashed write left beside their target.
    left: Vec<(WalkRoute, PathBuf)>,
    /// Files a write or a removal moved out of their path and left at a
    /// reserved name, which nothing removes, by path.
    kept: Vec<(WalkRoute, String)>,
    /// The volume of the directory the walk began at.
    volume: Option<u64>,
    /// Whether the walk entered a directory on another volume, where a
    /// change made elsewhere fires no event the root's watch hears.
    crossed: bool,
}

impl Walked {
    fn file_birth(&mut self, root: &Path, dir: &Path, birth: Option<u128>) -> bool {
        match require_birth(birth) {
            Ok(()) => true,
            Err(error) => {
                self.unread_file(root, dir, &error);
                false
            }
        }
    }

    fn passed_over(&self, relative: &str) -> bool {
        self.directories.iter().any(|dir| {
            dir.path.is_empty()
                || relative
                    .strip_prefix(&dir.path)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
    }

    fn unreadable(&mut self, root: &Path, dir: &Path, error: &std::io::Error) {
        let why = self.unread_file(root, dir, error);
        self.unlisted.get_or_insert(why);
    }

    /// Flags `dir` for a file in it the walk listed but could not open.
    fn unread_file(&mut self, root: &Path, dir: &Path, error: &std::io::Error) -> String {
        // Gone while the walk read it: moved or renamed, its files are
        // somewhere this walk did not look.
        let (flag, reason) = if error.kind() == std::io::ErrorKind::NotFound {
            (
                "gone",
                "went away while the walk read it, so this pass journals no missing file".into(),
            )
        } else {
            (
                "unreadable",
                format!("cannot be read ({error}), so the files bound in it are held"),
            )
        };
        let path = identity::relative(root, dir).unwrap_or_default();
        let why = format!("{path} {reason}");
        if !self.directories.iter().any(|dir| dir.path == path) {
            self.directories.push(Flagged {
                path,
                flag,
                reason,
                item: None,
            });
        }
        why
    }

    fn incomplete(&self) -> bool {
        self.directories
            .iter()
            .any(|dir| matches!(dir.flag, "gone" | "unreadable"))
    }
}

#[cfg(unix)]
fn is_loop(error: &std::io::Error) -> bool {
    error.raw_os_error() == Some(libc::ELOOP)
}

#[cfg(not(unix))]
fn is_loop(_: &std::io::Error) -> bool {
    false
}

/// Reopening a walked parent must prove every component is the same directory.
/// Keeping identities instead of descriptors bounds the walk's open files.
#[derive(Clone)]
struct WalkRoute {
    root: Directory,
    steps: Vec<(std::ffi::OsString, std::fs::Metadata)>,
}

impl WalkRoute {
    fn open(&self) -> std::io::Result<Directory> {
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

    fn child(&self, name: &std::ffi::OsStr, directory: &Directory) -> std::io::Result<Self> {
        let mut route = self.clone();
        let metadata = directory.metadata()?;
        require_birth(identity::born(&metadata))?;
        route.steps.push((name.to_owned(), metadata));
        Ok(route)
    }
}

#[cfg(unix)]
fn same_file(left: &std::fs::Metadata, right: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    left.dev() == right.dev()
        && left.ino() == right.ino()
        && same_birth(identity::born(left), identity::born(right))
}

fn same_birth(left: Option<u128>, right: Option<u128>) -> bool {
    left.is_some_and(|birth| birth > 0) && left == right
}

#[cfg(not(unix))]
fn same_file(_: &std::fs::Metadata, _: &std::fs::Metadata) -> bool {
    false
}

struct Captured {
    route: WalkRoute,
    name: std::ffi::OsString,
    metadata: RefCell<std::fs::Metadata>,
    /// The clock either side of the stat that took `metadata`.
    looked: Cell<(SystemTime, SystemTime)>,
}

/// A file's metadata and the clock either side of the stat that took it.
fn stat_timed(
    file: &std::fs::File,
) -> std::io::Result<(std::fs::Metadata, (SystemTime, SystemTime))> {
    let before = SystemTime::now();
    let metadata = file.metadata()?;
    Ok((metadata, (before, SystemTime::now())))
}

impl Captured {
    fn open(&self) -> std::io::Result<std::fs::File> {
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
    fn changed_within(&self, settle: Duration) -> bool {
        let (before, after) = self.looked.get();
        changed_at(&self.metadata.borrow())
            .is_some_and(|changed| within_settle(changed, before, after, settle))
    }

    fn read_settled(&self, settle: Option<Duration>) -> std::io::Result<Option<Vec<u8>>> {
        #[cfg(test)]
        tests::FILES_READ.with(|count| count.set(count.get() + 1));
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

    fn read(&self) -> std::io::Result<Vec<u8>> {
        Ok(self
            .read_settled(None)?
            .expect("a read without a settling interval never waits"))
    }
}

fn walk(root: &Path, dir: &Path, directory: &Directory, lists: &Lists, walked: &mut Walked) {
    let route = WalkRoute {
        root: directory.clone(),
        steps: Vec::new(),
    };
    walked.volume = device(directory);
    walk_at(root, dir, directory, &route, lists, walked);
}

/// A directory it cannot read is reported and passed over, so one does not
/// stop the scan of every other.
fn walk_at(
    root: &Path,
    dir: &Path,
    directory: &Directory,
    route: &WalkRoute,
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
        let kind = match directory.entry_kind(entry) {
            Ok(kind) => kind,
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
            walked.crossed |= walked.volume.is_some() && device(&child) != walked.volume;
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
                });
            } else {
                match route.child(&name, &child) {
                    Ok(route) => walk_at(root, &path, &child, &route, lists, walked),
                    Err(error) => walked.unreadable(root, &path, &error),
                }
            }
        } else if kind == crate::directory::FileType::RegularFile {
            take_file(
                (root, dir, directory, route),
                (&name, path, relative),
                lists,
                walked,
            );
        }
    }
}

/// What the walk makes of a regular file: a file a crashed write left, a file
/// the folder takes, opened and its metadata captured, or a secret.
fn take_file(
    (root, dir, directory, route): (&Path, &Path, &Directory, &WalkRoute),
    (name, path, relative): (&std::ffi::OsString, PathBuf, String),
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
        tests::FILES_CAPTURED.with(|count| count.set(count.get() + 1));
        match directory.capture_file(entry).and_then(|file| {
            let (metadata, looked) = stat_timed(&file)?;
            Ok(Captured {
                metadata: RefCell::new(metadata),
                looked: Cell::new(looked),
                route: route.clone(),
                name: name.clone(),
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
                    // An identity can prove a move even where unread bytes
                    // leave the rest of this inventory incomplete.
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

fn one_per_name(
    paths: &[PathBuf],
    keys: Vec<String>,
    snapshot: &[state::Bound],
    report: &mut ScanReport,
) -> (Vec<PathBuf>, Vec<String>) {
    let bound: HashSet<&str> = snapshot.iter().map(|row| row.path.as_str()).collect();
    let holders = names::holders(&keys, |key| bound.contains(key));
    let mut kept = (Vec::new(), Vec::new());
    for (at, (path, key)) in paths.iter().zip(&keys).enumerate() {
        let held = holders[at];
        if held == at {
            kept.0.push(path.clone());
            kept.1.push(key.clone());
        } else {
            report.flagged.push(Flagged {
                path: key.clone(),
                flag: "name",
                reason: format!(
                    "differs from {} only in case or Unicode form, which a folder reads as one name, so it is held until one of them is renamed",
                    keys[held]
                ),
                item: None,
            });
        }
    }
    kept
}

/// The files a pass found but does not read, by what each carries: such a
/// file keeps its item.
#[derive(Default)]
struct Carriers {
    by_mark: HashMap<String, String>,
    by_id: HashMap<String, Vec<String>>,
    /// Each such file's identity and id line, by path.
    at: HashMap<String, (Option<String>, Option<String>)>,
}

/// The file that carries a binding, and the identity to record for it where
/// only its path named it.
struct Carrying<'a> {
    key: &'a str,
    identity: Option<&'a str>,
}

impl Carriers {
    /// The file that cannot be read and why, since it may carry any item.
    fn of<'a>(
        walked: &Walked,
        files: impl IntoIterator<Item = (&'a Path, &'a str, bool)>,
    ) -> std::result::Result<Carriers, (String, std::io::Error)> {
        let mut carriers = Carriers::default();
        #[cfg(debug_assertions)]
        crate::fault::hold(|| "folder-sweep-carriers");
        for (path, key, read_id) in files {
            let captured = walked.opened.get(path);
            let mark = captured
                .and_then(|captured| identity::of(&captured.metadata.borrow()))
                .or_else(|| walked.unread.get(path).copied())
                .map(|mark| mark.key());
            if let Some(mark) = &mark {
                carriers.by_mark.insert(mark.clone(), key.to_string());
            }
            let mut id = None;
            if read_id && carries_frontmatter(path) {
                let bytes = captured
                    .ok_or_else(|| std::io::Error::other("the walk could not open it"))
                    .and_then(Captured::read)
                    .map_err(|error| (key.to_string(), error))?;
                id = document::id_line_of(&bytes);
                if let Some(id) = &id {
                    carriers
                        .by_id
                        .entry(id.clone())
                        .or_default()
                        .push(key.to_string());
                }
            }
            carriers.at.insert(key.to_string(), (mark, id));
        }
        Ok(carriers)
    }

    /// By identity, then the item's id line, then a file still at the path
    /// last `recorded` as carrying it that names no other item, since a save
    /// that replaces a file gives it a new identity. A backup of the bound
    /// file carries nothing (`backup_of`).
    fn carrying(&self, bound: &state::Bound, recorded: Option<&str>) -> Option<Carrying<'_>> {
        let carries = |key: &&String| !backup_of(&bound.path, key);
        let found = bound
            .identity
            .as_deref()
            .and_then(|mark| self.by_mark.get(mark))
            .filter(carries)
            .or_else(|| {
                self.by_id
                    .get(&bound.item_id)
                    .and_then(|keys| keys.iter().find(carries))
            });
        if let Some(key) = found {
            return Some(Carrying {
                key,
                identity: None,
            });
        }
        let (key, (mark, id)) = self.at.get_key_value(recorded?)?;
        if !carries(&key) || id.as_ref().is_some_and(|id| *id != bound.item_id) {
            return None;
        }
        Some(Carrying {
            key,
            identity: mark
                .as_deref()
                .filter(|mark| bound.identity.as_deref() != Some(*mark)),
        })
    }
}

/// Whether `key` is the file bound at `bound` with a suffix added, in its
/// directory: the backup `sed -i.bak` and many editors leave beside a file
/// they save by renaming the original away.
fn backup_of(bound: &str, key: &str) -> bool {
    key.strip_prefix(bound)
        .is_some_and(|suffix| !suffix.is_empty() && !suffix.contains('/'))
}

struct Scanned {
    key: String,
    path: PathBuf,
    text: String,
    hash: String,
    /// Device, inode and birth time, where the filesystem gave a usable
    /// three.
    mark: Option<String>,
    /// Whether the file has another name on the disk, which may be another
    /// folder's file.
    linked: bool,
    born: Option<u128>,
    id: Option<String>,
    /// The version its `marfa_version` line names, where that is one the
    /// server could have minted.
    line: Option<i64>,
    unreadable: Option<String>,
    deferred: bool,
    source: Option<Vec<u8>>,
    /// `None` on a volume that keeps no permission.
    executable: Option<bool>,
    /// An old buffer taken over the file a pull moved, at this file's path.
    folded: bool,
}

/// The title a rename gives an item, and what the item held under it.
struct Retitle {
    r#type: String,
    field: String,
    title: String,
    held: Option<Value>,
    version: i64,
}

impl Retitle {
    /// Why the copy would refuse `title` as the item's, where it would.
    fn refusal(&self, title: &str, catalog: &Catalog) -> Option<CoreError> {
        let mut properties = Map::new();
        properties.insert(self.field.clone(), Value::String(title.into()));
        catalog
            .validate_properties(&self.r#type, &properties, false)
            .err()
            .map(CoreError::from)
            .filter(local_admission_refusal)
    }
}

impl Scanned {
    fn deferred(
        root: &Path,
        path: &Path,
        mark: Option<String>,
        captured: Option<&Captured>,
    ) -> Result<Self> {
        Ok(Self {
            key: identity::relative(root, path)?,
            path: path.to_path_buf(),
            mark,
            linked: captured
                .is_some_and(|captured| identity::hard_linked(&captured.metadata.borrow())),
            born: captured.and_then(|captured| identity::born(&captured.metadata.borrow())),
            text: String::new(),
            hash: String::new(),
            id: None,
            line: None,
            unreadable: None,
            deferred: true,
            source: None,
            executable: None,
            folded: false,
        })
    }

    /// The identity a binding records: none for a hard link, whose identity
    /// another folder's file may share.
    fn recorded_mark(&self) -> Option<String> {
        self.mark.clone().filter(|_| !self.linked)
    }

    fn document(&self) -> document::Document {
        #[cfg(test)]
        tests::DOCUMENTS_READ.with(|read| read.set(read.get() + 1));
        if is_document(&self.path) {
            document_of(&self.path, &self.text)
        } else {
            document::read_body(&String::from_utf8_lossy(
                self.source.as_deref().unwrap_or_default(),
            ))
        }
    }
}

/// A document's front matter and body, read as the scan reads them.
fn document_of(path: &Path, text: &str) -> document::Document {
    if carries_frontmatter(path) {
        document::read(text)
    } else {
        document::read_body(text)
    }
}

/// Keyed by the file's place in the scan.
type Waiting = HashMap<usize, String>;

impl Folder {
    /// Whether the copy holds the item, and as bytes rather than as a document.
    /// The item decides, not the name of the file it is at.
    fn file_item(&self, item_id: &str, catalog: &Catalog) -> Result<bool> {
        Ok(self
            .core
            .get(item_id)?
            .is_some_and(|item| bytes_of(&item, catalog).is_some()))
    }

    fn peers(&self) -> Peers<'_> {
        let (registry, lost) = self.register();
        Peers::of(self, registry.filter(|_| lost))
    }

    fn pushes(&self, path: &Path, settings: &Settings, catalog: &Catalog) -> bool {
        is_document(path) || self.file_type_of(path, settings, catalog).is_some()
    }

    fn file_type_of(&self, path: &Path, settings: &Settings, catalog: &Catalog) -> Option<String> {
        let file_type = bytes_type(path, catalog)?;
        settings
            .holds_type(catalog, &file_type)
            .then_some(file_type)
    }

    /// A document's links and lines, to read once every file is bound.
    fn edge_work(&self, file: &Scanned, item_id: &str, bound: Option<&state::Bound>) -> EdgeWork {
        let document = file.document();
        EdgeWork {
            path: file.key.clone(),
            item_id: item_id.to_string(),
            links: document.links,
            front: document.front,
            had_links: bound.map(|bound| bound.links.clone()).unwrap_or_default(),
            had_embeds: bound.map(|bound| bound.embeds.clone()).unwrap_or_default(),
            had_unattached: bound
                .map(|bound| bound.writes.unattached.clone())
                .unwrap_or_default(),
            had_lines: bound.map(|bound| bound.lines.clone()).unwrap_or_default(),
            embeds: Vec::new(),
            refused_lookups: BTreeMap::new(),
        }
    }

    fn bind_held(
        &self,
        file: &Scanned,
        item_id: &str,
        bound: Option<&state::Bound>,
        held: String,
        named: Option<&(String, Option<Value>)>,
    ) -> Result<()> {
        let links = bound.map(|bound| bound.links.clone()).unwrap_or_default();
        let embeds = bound.map(|bound| bound.embeds.clone()).unwrap_or_default();
        let lines = bound.map(|bound| bound.lines.clone()).unwrap_or_default();
        let mut writes = bound.map(|bound| bound.writes.clone()).unwrap_or_default();
        // Counted, as a save that queues is, so an answer to an earlier save
        // reads as earlier than the bytes held here.
        writes.save += i64::from(bound.is_none_or(|bound| bound.content_hash != file.hash));
        let kept = Kept {
            edit_line: bound.and_then(|bound| bound.edit_line),
            own: bound.and_then(|bound| bound.own.clone()),
            held: Some(held),
            writes,
            named: named.cloned(),
            bytes: false,
            blob: bound.and_then(|bound| bound.blob.clone()),
        };
        self.bind_scanned(file, item_id, (links, embeds), lines, kept)
    }

    /// Whether a file at `path` takes the name `title` makes, where it was
    /// in step with the title it showed before, `was`, or that was blank.
    fn follows_title(&self, path: &str, was: Option<&str>, title: &str) -> bool {
        let name = name_of(path);
        !title.trim().is_empty()
            && !names::in_step(name, title)
            && was.is_none_or(|was| was.trim().is_empty() || names::in_step(name, was))
    }
}

const LOCAL_ADMISSION_REFUSAL: &str = "refused: local item validation: ";

/// How a person is told a file is held for its size.
const OVER_LIMIT_SAID: &str = "This file is ";

/// The words of a hold the copy made for a file's size, as the error reads.
fn over_limit_words(held: &str) -> Option<&str> {
    held.strip_prefix(LOCAL_ADMISSION_REFUSAL)?
        .strip_prefix("validation (over_request_limit): ")?
        .strip_prefix(crate::model::OVER_REQUEST_LIMIT_WRITE)
}

/// What a file's record holds for a write the drain refused unsent for its
/// size, so the scan judges it as it judges a hold it made itself.
fn over_limit_held(reason: &str, refusal: Option<&crate::model::Refusal>) -> Option<String> {
    refusal?.request_limit?;
    Some(format!(
        "{LOCAL_ADMISSION_REFUSAL}validation ({}): {reason}",
        crate::model::OVER_REQUEST_LIMIT,
    ))
}

fn local_refusal_prefix() -> &'static str {
    LOCAL_ADMISSION_REFUSAL
        .strip_prefix(state::REFUSED)
        .unwrap_or(LOCAL_ADMISSION_REFUSAL)
}

/// A local refusal as a refused write records it, as the server's reads.
fn local_refusal_reason(error: &CoreError) -> String {
    format!("{}{error}", local_refusal_prefix())
}

/// Whether the copy refused the write, a judgement it can make again; the
/// server's refusal stands until the file changes.
fn copy_refused(refused: &state::Refused) -> bool {
    refused.reason.starts_with(local_refusal_prefix())
}

/// What the copy refuses a write for before queueing it: a field the type
/// does not take, a type it does not hold, a tag or property name the
/// server would refuse, and an edge, or a move of an item to another type,
/// that the edge rules refuse. A folder holds the file it refuses as it
/// holds one the server refuses, and the scan goes on.
fn local_admission_refusal(error: &CoreError) -> bool {
    matches!(error, CoreError::Validation {code, ..}
        if matches!(code.as_str(), "invalid_properties" | "validation_error"
            | "edge_constraint_violation" | "edge_cycle" | crate::model::OVER_REQUEST_LIMIT))
        || matches!(error, CoreError::NotFound {code, ..} if code == "item_not_found")
        || matches!(error, CoreError::UnknownType { .. })
}

/// Whether a trash or a purge now out at the server is all that refused the
/// write, which is taken once that is answered.
fn removal_holds(error: &CoreError) -> bool {
    matches!(error, CoreError::Validation { code, server: None, .. }
        if code == crate::store::ITEM_BEING_REMOVED)
}

fn state_conflict(error: &CoreError) -> bool {
    matches!(error, CoreError::Validation { code, server: None, .. } if code == "state_conflict")
}

fn local_properties_refusal(bound: &state::Bound) -> bool {
    bound
        .held
        .as_deref()
        .is_some_and(|reason| reason.starts_with(LOCAL_ADMISSION_REFUSAL))
}

/// The writes the file's record waits on the answer of, by id.
fn waited_on(bound: &state::Bound) -> Vec<String> {
    bound
        .writes
        .queued
        .iter()
        .map(|queued| queued.id.clone())
        .collect()
}

/// Whether a move was answered that another machine deleted its edge first.
fn gone_before_its_move(row: &crate::model::QueuedWrite) -> bool {
    row.kind == WriteKind::UpdateEdge
        && row.verdict == Some(crate::model::Verdict::Refused)
        && row.reason.as_deref() == Some("edge_not_found")
}

/// Kept with the end it named before, so a refusal can point the record back
/// there.
struct MovedLine {
    from: String,
    to: state::Line,
}

/// Read from the row, since the copy may no longer hold the edge once the
/// server has answered.
fn moved_line(
    conn: &rusqlite::Connection,
    row: &crate::model::QueuedWrite,
    bound: &state::Bound,
) -> Result<Option<MovedLine>> {
    let (Some(source), Some(target), Some(edge_id)) = (&row.item_id, &row.to_id, &row.edge_id)
    else {
        return Ok(None);
    };
    let body: Value = serde_json::from_str(&crate::store::payload_of(conn, &row.id)?)?;
    let (end, from, to) = match (body["from_id"].as_str(), body["to_id"].as_str()) {
        (None, Some(to)) if source == &bound.item_id => {
            (marfa_rules::catalog::End::From, target, to)
        }
        (Some(to), None) if target == &bound.item_id => (marfa_rules::catalog::End::To, source, to),
        _ => return Ok(None),
    };
    let edge_type = match crate::store::edge_ends(conn, edge_id)? {
        Some(edge) => edge.edge_type,
        None => match bound
            .lines
            .iter()
            .find(|line| line.end == end && line.other == to)
        {
            Some(line) => line.edge_type.clone(),
            None => return Ok(None),
        },
    };
    Ok(Some(MovedLine {
        from: from.clone(),
        to: state::Line {
            edge_type,
            end,
            other: to.to_string(),
        },
    }))
}

fn edge_change(
    conn: &rusqlite::Connection,
    row: &crate::model::QueuedWrite,
    item_id: &str,
) -> Result<Option<state::Change>> {
    let (Some(source), Some(target)) = (&row.item_id, &row.to_id) else {
        return Ok(None);
    };
    let body: Value = serde_json::from_str(&crate::store::payload_of(conn, &row.id)?)?;
    let Some(edge_type) = body["edge_type"].as_str() else {
        return Ok(None);
    };
    let (end, other) = if source == item_id {
        (marfa_rules::catalog::End::From, target)
    } else {
        (marfa_rules::catalog::End::To, source)
    };
    Ok(Some(state::Change::Edge {
        line: state::Line {
            edge_type: edge_type.to_string(),
            end,
            other: other.clone(),
        },
        shown: row.kind == WriteKind::CreateEdge,
    }))
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Drained {
    #[serde(flatten)]
    pub report: crate::DrainReport,
    pub rebased: usize,
    pub gave_way: usize,
    /// The writes giving way withdrew, which a verdict an earlier drain of
    /// the same sync told leaves with.
    #[serde(skip)]
    pub(crate) withdrawn: HashSet<String>,
}

impl Drained {
    /// Takes in a later drain of the same sync, so the two read as one.
    pub(crate) fn absorb(&mut self, later: Drained) {
        self.report.absorb(later.report);
        self.rebased += later.rebased;
        self.gave_way += later.gave_way;
        self.withdrawn.extend(later.withdrawn);
        let withdrawn = &self.withdrawn;
        self.report
            .verdicts
            .retain(|verdict| !withdrawn.contains(&verdict.id));
    }
}

impl Folder {
    /// Its passes are one drain: another on the store waits for all of them.
    pub fn drain(&self) -> Result<Drained> {
        self.drain_in(false)
    }

    /// Whether the queue holds a write no drain has answered, as a pull's
    /// placement or edit leaves one. Taken as yes where the queue cannot be
    /// read.
    pub(super) fn has_unanswered_writes(&self) -> bool {
        self.core
            .conn()
            .and_then(|conn| crate::store::has_unanswered_writes(&conn))
            .unwrap_or(true)
    }

    /// `drain`, for a watch where `watched`, which waits out
    /// `placement::GIVE_WAY_REREAD` before it reads again for a give-way.
    pub(super) fn drain_in(&self, watched: bool) -> Result<Drained> {
        self.drain_keeping(watched).map_err(|cut| cut.error)
    }

    /// `drain_in`, keeping what a drain that ends in an error settled before
    /// it. The refusals among them are remembered and their files held, as
    /// for a drain that ends well; nothing is read from the server for them,
    /// since the error may say the copy can no longer be read from.
    pub(super) fn drain_keeping(
        &self,
        watched: bool,
    ) -> std::result::Result<Drained, Cut<Drained>> {
        let one = self.core.one_drain();
        let mut report = crate::DrainReport::empty();
        let mut rebased = 0;
        let ended = self
            .clear_answered_if_due()
            .and_then(|_| self.drain_rebasing(&one, &mut report, &mut rebased))
            .err();
        if let Some(drain_error) = ended {
            // A refusal that could not be remembered is told in place of the
            // drain's own error, since a caller that went on would lose it.
            let error = self
                .remember_refusals(&report)
                .and_then(|()| self.hold_refused())
                .err()
                .unwrap_or(drain_error);
            return Err(Cut {
                error,
                settled: Box::new(Drained {
                    report,
                    rebased,
                    gave_way: 0,
                    withdrawn: HashSet::new(),
                }),
            });
        }
        let settled = (|| {
            // Queued even where the drain stopped, so the copy holds the edge the line asks for.
            self.make_edges_gone_before_their_move()?;
            let gave_way = self.settle_placements(&mut report, watched)?;
            self.keep_wait(&report)?;
            self.hold_refused()?;
            Ok(gave_way)
        })();
        let drained = |report, (gave_way, withdrawn)| Drained {
            report,
            rebased,
            gave_way,
            withdrawn,
        };
        match settled {
            Ok(gave_way) => Ok(drained(report, gave_way)),
            Err(error) => Err(Cut {
                error,
                settled: Box::new(drained(report, (0, HashSet::new()))),
            }),
        }
    }

    /// Drains, and again for as long as the edits the server could not
    /// apply are rebased, taking each drain's report into `report`.
    fn drain_rebasing(
        &self,
        one: &std::sync::MutexGuard<'_, ()>,
        report: &mut crate::DrainReport,
        rebased: &mut usize,
    ) -> Result<()> {
        loop {
            match self.core.drain_held(one) {
                Ok(later) => report.absorb(later),
                Err(cut) => {
                    report.absorb(*cut.settled);
                    return Err(cut.error);
                }
            }
            if report.stopped.is_some() || report.unavailable.is_some() {
                return Ok(());
            }
            let now = self.rebase_thinned()? + self.make_edges_gone_before_their_move()?;
            if now == 0 {
                return Ok(());
            }
            *rebased += now;
        }
    }

    /// Read from the queue rather than this drain's report, so a refusal a plain
    /// device drain was answered holds its file too.
    fn hold_refused(&self) -> Result<()> {
        let conn = self.core.conn()?;
        for mut bound in state::bound_awaiting(&conn)? {
            let was = (
                bound.writes.clone(),
                bound.lines.clone(),
                bound.edit_line,
                bound.held.clone(),
            );
            let queue = crate::store::queued_writes_named(&conn, &waited_on(&bound))?;
            for verdict in &queue {
                let Some(at) = bound.writes.queued.iter().position(|q| q.id == verdict.id) else {
                    continue;
                };
                let save = bound.writes.queued[at].save;
                let row = verdict;
                let mut moved: Option<MovedLine> = None;
                let change = match row.kind {
                    WriteKind::UpdateItem => state::Change::Edit,
                    WriteKind::AddTag => state::Change::AddTag(row.tag.clone().unwrap_or_default()),
                    WriteKind::RemoveTag => {
                        state::Change::RemoveTag(row.tag.clone().unwrap_or_default())
                    }
                    WriteKind::TransitionItem => {
                        let body: Value =
                            serde_json::from_str(&crate::store::payload_of(&conn, &row.id)?)?;
                        match body["state"].as_str().and_then(|state| state.parse().ok()) {
                            Some(state) => state::Change::State(state),
                            None => continue,
                        }
                    }
                    WriteKind::CreateEdge | WriteKind::DeleteEdge => {
                        match edge_change(&conn, row, &bound.item_id)? {
                            Some(change) => change,
                            None => continue,
                        }
                    }
                    WriteKind::UpdateEdge => match moved_line(&conn, row, &bound)? {
                        Some(line) => {
                            let change = state::Change::Edge {
                                line: line.to.clone(),
                                shown: true,
                            };
                            moved = Some(line);
                            change
                        }
                        None => continue,
                    },
                    _ => continue,
                };
                let change = default_edges::as_default(change, &bound, at);
                // Left for the next drain that is not stopped to make the edge it asks for.
                if moved.is_some() && gone_before_its_move(row) {
                    continue;
                }
                // A delete of an edge already gone did what it was asked.
                let gone = row.kind == WriteKind::DeleteEdge
                    && verdict.reason.as_deref() == Some("edge_not_found");
                let over_limit = verdict
                    .reason
                    .as_deref()
                    .and_then(|reason| over_limit_held(reason, verdict.refusal.as_ref()));
                // A file's edit carries the whole file, as a title's alone
                // does not, so an answer to its last save says what became of
                // the bytes it holds now.
                let ends_size_hold = over_limit.is_none()
                    && verdict.verdict != Some(crate::model::Verdict::Conflicted)
                    && matches!(change, state::Change::Edit)
                    && save == bound.writes.save
                    && bound.writes.queued[at].line.is_some();
                match verdict.verdict {
                    // Held as a hold the scan made, so it is judged again.
                    Some(crate::model::Verdict::Refused) if over_limit.is_some() => {
                        bound.held = over_limit;
                    }
                    Some(crate::model::Verdict::Refused) if !gone => {
                        let code = verdict.reason.clone().unwrap_or_default();
                        let message = row
                            .answer
                            .as_deref()
                            .and_then(|answer| serde_json::from_str::<Value>(answer).ok())
                            .and_then(|answer| {
                                answer["error"]["message"].as_str().map(str::to_string)
                            });
                        // A refused move left the edge where it was, so the record names it there again.
                        if let Some(moved) = &moved {
                            for line in &mut bound.lines {
                                if *line == moved.to {
                                    line.other = moved.from.clone();
                                }
                            }
                        }
                        let refused = state::Refused {
                            reason: default_edges::reason_of(
                                &change,
                                match message {
                                    Some(message) => format!("{code}: {message}"),
                                    None => code,
                                },
                            ),
                            change,
                            save,
                        };
                        bound.writes.keep_refused(refused);
                    }
                    Some(
                        crate::model::Verdict::Accepted
                        | crate::model::Verdict::Merged
                        | crate::model::Verdict::Refused,
                    ) => {
                        bound.writes.refused.retain(|refused| {
                            refused.save >= save || !change.supersedes(&refused.change)
                        });
                    }
                    // Answered, its own value set aside in a copy beside the row.
                    Some(crate::model::Verdict::Conflicted) => {}
                    // Kept with its line spent, since it may have landed;
                    // released, it is answered here again.
                    Some(crate::model::Verdict::Dead) => continue,
                    _ => continue,
                }
                if ends_size_hold
                    && bound
                        .held
                        .as_deref()
                        .is_some_and(|held| over_limit_words(held).is_some())
                {
                    bound.held = None;
                }
                // A refused edit spends no line.
                let spent = bound.writes.queued.remove(at).line;
                if verdict.verdict != Some(crate::model::Verdict::Refused)
                    && let Some(line) = spent
                {
                    bound.edit_line = Some(bound.edit_line.unwrap_or(0).max(line));
                }
            }
            if (&bound.writes, &bound.lines, bound.edit_line, &bound.held)
                != (&was.0, &was.1, was.2, &was.3)
            {
                state::bind(&conn, &bound)?;
            }
        }
        Ok(())
    }

    /// Makes the edge a line names where its move was answered that another
    /// machine deleted the edge first: the line still asks for it.
    fn make_edges_gone_before_their_move(&self) -> Result<usize> {
        let mut made = 0;
        let bounds = state::bound_awaiting(&*self.core.conn()?)?;
        for mut bound in bounds {
            let queue = crate::store::queued_writes_named(&*self.core.conn()?, &waited_on(&bound))?;
            let mut changed = false;
            let mut at = 0;
            while at < bound.writes.queued.len() {
                let Some(row) = queue
                    .iter()
                    .find(|row| row.id == bound.writes.queued[at].id)
                else {
                    at += 1;
                    continue;
                };
                if !gone_before_its_move(row) {
                    at += 1;
                    continue;
                }
                let Some(moved) = moved_line(&*self.core.conn()?, row, &bound)? else {
                    at += 1;
                    continue;
                };
                let body: Value =
                    serde_json::from_str(&crate::store::payload_of(&*self.core.conn()?, &row.id)?)?;
                let (from_id, to_id) = match moved.to.end {
                    marfa_rules::catalog::End::From => {
                        (bound.item_id.clone(), moved.to.other.clone())
                    }
                    marfa_rules::catalog::End::To => {
                        (moved.to.other.clone(), bound.item_id.clone())
                    }
                };
                // Kept against a restore, the edge would stand in the way of
                // the one the line asks for (`device/read-back-missing-kept`).
                if let Some(edge_id) = row.edge_id.as_deref() {
                    let mut conn = self.core.conn()?;
                    let tx = conn.transaction()?;
                    crate::store::restored::let_go_of_replaced_edge(&tx, edge_id)?;
                    tx.commit()?;
                }
                let made_again = self.core.create_edge(&crate::model::EdgeDraft {
                    from_id,
                    to_id,
                    edge_type: moved.to.edge_type.clone(),
                    properties: body["properties"].as_object().cloned().unwrap_or_default(),
                    id: None,
                });
                // Left for a later drain, as the move still asks for it.
                if made_again.as_ref().is_err_and(removal_holds) {
                    at += 1;
                    continue;
                }
                changed = true;
                match made_again {
                    // Held as the server's refusal of the move would hold it.
                    Err(error) if local_admission_refusal(&error) => {
                        let save = bound.writes.queued.remove(at).save;
                        let refused = state::Refused {
                            change: state::Change::Edge {
                                line: moved.to,
                                shown: true,
                            },
                            save,
                            reason: local_refusal_reason(&error),
                        };
                        bound.writes.keep_refused(refused);
                    }
                    other => {
                        bound.writes.queued[at].id = other?.id;
                        made += 1;
                        at += 1;
                    }
                }
            }
            if changed {
                state::bind(&*self.core.conn()?, &bound)?;
            }
        }
        Ok(made)
    }

    /// Only the first `ancestor_unavailable` edit of each item: the next was
    /// made against it, so it goes on its answer, a pass later.
    fn rebase_thinned(&self) -> Result<usize> {
        let queue = crate::store::read_writes(
            &*self.core.conn()?,
            "WHERE kind = ?1 AND verdict = ?2 AND reason = ?3",
            [
                WriteKind::UpdateItem.as_str(),
                crate::model::Verdict::Blocked.as_str(),
                BlockedReason::AncestorUnavailable.as_str(),
            ],
        )?;
        let mut first: HashSet<&str> = HashSet::new();
        let mut rebased = 0;
        for row in &queue {
            let Some(item_id) = row.item_id.as_deref() else {
                continue;
            };
            if row.kind != WriteKind::UpdateItem
                || row.blocked_reason() != Some(BlockedReason::AncestorUnavailable)
                || !first.insert(item_id)
            {
                continue;
            }
            if self.core.rebase_on_held(&row.id)? {
                rebased += 1;
            }
        }
        Ok(rebased)
    }
}

impl Folder {
    fn keeps_permissions(&self) -> bool {
        *self
            .permissions
            .get_or_init(|| executable::kept(&self.state_dir))
    }

    /// The pass includes pinned members that the credential's source filter
    /// hides from listings.
    fn members(&self, settings: &Settings) -> Result<HashSet<String>> {
        Ok(self
            .core
            .held_by(&*self.holds_by(settings)?)?
            .into_iter()
            .map(|item| item.id)
            .collect())
    }

    fn render(
        &self,
        item: &Item,
        path: &str,
        line: Option<i64>,
        catalog: &Catalog,
        edge_types: &EdgeTypes,
        lines: LinesBy<'_>,
    ) -> Result<Rendered> {
        #[cfg(test)]
        tests::RENDERED.with(|rendered| rendered.set(rendered.get() + 1));
        #[cfg(test)]
        tests::RENDERED_ITEMS.with(|rendered| rendered.borrow_mut().insert(item.id.clone()));
        #[cfg(debug_assertions)]
        crate::fault::hold(|| "folder-render");
        let rendered = self.render_with(item, path, line, catalog, edge_types, lines)?;
        let (names, typed, recorded) = lines;
        // A file this directory never had is written in the form its
        // placement holds, through the same rewrite as a file it had.
        if typed.is_none()
            && carries_frontmatter(Path::new(path))
            && let Ok(text) = &rendered.text
            && let Some(form) = self.placement(&item.id)?.and_then(|edge| {
                edge.properties
                    .get(form::FORM_PROPERTY)
                    .and_then(form::Form::read)
            })
            && let Some(stand_in) = form.stand_in(&document::read(text).front, &item.occurred_at)
        {
            let shaped = self.render_with(
                item,
                path,
                line,
                catalog,
                edge_types,
                (names, Some(&stand_in), recorded),
            )?;
            if shaped.text.is_ok() {
                return Ok(shaped);
            }
        }
        Ok(rendered)
    }

    fn render_with(
        &self,
        item: &Item,
        path: &str,
        line: Option<i64>,
        catalog: &Catalog,
        edge_types: &EdgeTypes,
        lines: LinesBy<'_>,
    ) -> Result<Rendered> {
        let body_field = fields::body_field(catalog, &item.r#type);
        let body = item
            .properties
            .get(body_field)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let links = self.body_links(item, &body, catalog, lines.0)?;
        if !carries_frontmatter(Path::new(path)) {
            return Ok(Rendered {
                text: Ok(body),
                links,
                embeds: Vec::new(),
                lines: Vec::new(),
            });
        }
        // An embed is the body's reference, as a link is, and attaches a
        // file the query does not hold.
        let mut embeds: Vec<String> = Vec::new();
        for id in self
            .shown_in(item, path, &body, catalog)?
            .into_iter()
            .filter_map(|shown| shown.item)
        {
            if id != item.id && !embeds.contains(&id) {
                embeds.push(id);
            }
        }
        let mut shown = links.clone();
        shown.extend(embeds.iter().filter(|id| !links.contains(id)).cloned());
        let mut outside = embeds.clone();
        if !outside.is_empty() {
            let settings = self.settings()?;
            let held = self
                .core
                .held_among(&*self.holds_by(&settings)?, &outside)?;
            outside.retain(|id| !held.contains(id));
        }
        let (names, typed, recorded) = lines;
        let mut front = fields::lines_of(item, typed.map(|document| &document.front))?;
        // A file that already says when the item happened goes on saying it,
        // and a blank line stays blank where there is no time to show.
        match typed.and_then(|document| document.front.get(fields::OCCURRED_AT_FIELD)) {
            Some(Value::Null) if !front.contains_key(fields::OCCURRED_AT_FIELD) => {
                front.insert(fields::OCCURRED_AT_FIELD.into(), Value::Null);
            }
            Some(_) => {
                front.insert(
                    fields::OCCURRED_AT_FIELD.into(),
                    Value::String(item.occurred_at.clone()),
                );
            }
            None => {}
        }
        for (field, value) in &item.properties {
            if field != body_field && !fields::reserved(field, edge_types) {
                front.insert(field.clone(), value.clone());
            }
        }
        let (entries, written) = self.lines_for(
            item,
            edge_types,
            catalog,
            names,
            typed.map(|document| &document.front),
            (&shown, &outside),
            recorded,
        )?;
        front.extend(entries);
        front.insert(ID_FIELD.into(), Value::String(item.id.clone()));
        if let Some(line) = line {
            front.insert(VERSION_FIELD.into(), Value::from(line));
        }
        if let Some(typed) = typed {
            fields::keep_empty_properties(&mut front, &typed.front, edge_types, body_field);
            fields::keep_equivalent(&mut front, &typed.front, edge_types);
        }
        Ok(Rendered {
            text: if crate::fault::named("render-frontmatter").as_deref() == Some(path) {
                Err(CoreError::Invalid(
                    "cannot preserve this frontmatter: injected rendering failure".into(),
                ))
            } else {
                document::write(&front, &body, typed)
            },
            links,
            embeds,
            lines: written,
        })
    }
}

/// What a render writes lines by: the copy's names, the file's own lines,
/// and the edges its record says it carried.
type LinesBy<'a> = (&'a Names, Option<&'a document::Document>, &'a [state::Line]);

struct Rendered {
    // Byte preservation can fail for one document. Read authority and store
    // errors from constructing its fields still fail the whole operation.
    text: Result<String>,
    links: Vec<String>,
    embeds: Vec<String>,
    lines: Vec<state::Line>,
}

#[derive(Default)]
struct Kept {
    edit_line: Option<i64>,
    own: Option<fields::OwnBase>,
    held: Option<String>,
    writes: state::Writes,
    /// A title line edited away from the title the file's name was made
    /// from: the field, and what the agreed presentation goes on showing.
    named: Option<(String, Option<Value>)>,
    /// Bound as a file item, whose binding holds no presentation, as a pull's
    /// does: its bytes are no text.
    bytes: bool,
    /// The blob a file item's file was sent as, or last agreed at.
    blob: Option<String>,
}

fn blank(value: &Value) -> bool {
    value.is_null() || value.as_str().is_some_and(|text| text.trim().is_empty())
}

/// The status change time where the system keeps one, which an editor
/// restoring the modification time does not move back.
fn changed_at(metadata: &std::fs::Metadata) -> Option<SystemTime> {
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
fn within_settle(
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

/// What a quick pass compares with what its last read recorded.
fn stat_metadata(metadata: &std::fs::Metadata) -> Option<String> {
    let modified = metadata
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some(format!(
        "{}:{modified}:{}",
        metadata.len(),
        executable::of(metadata)
    ))
}

fn bytes_type(path: &Path, catalog: &Catalog) -> Option<String> {
    if is_document(path) {
        return None;
    }
    let named = crate::blob::file_type_for(&crate::blob::mime_type_for(path, None), None);
    Some(if catalog.known(&named) {
        named
    } else {
        FILE_TYPE.to_string()
    })
}

pub const LINK_EDGE: &str = "references";

/// Only a version the server could have minted.
fn line_of(front: &Map<String, Value>) -> Option<i64> {
    version_named(front.get(VERSION_FIELD)?)
}

fn version_named(line: &Value) -> Option<i64> {
    // An editor typing the line as text writes it quoted.
    let number = match line {
        Value::String(text) => text.trim().parse::<f64>().ok()?,
        other => other.as_f64()?,
    };
    // `1.0` is the version 1; `1.5` names none.
    (number.fract() == 0.0 && number >= 1.0 && number <= i64::MAX as f64).then_some(number as i64)
}

/// `hydrated` where the log had aged past the cursor or the settings ask for
/// another slice.
#[derive(Debug, Clone, Serialize)]
pub struct CaughtUp {
    pub caught_up: Option<crate::model::CatchUpReport>,
    pub hydrated: Option<crate::model::HydrateReport>,
}

/// Directory opens enforce the same component rule again when they operate.
fn plainly_inside(root: &Directory, relative: &str) -> bool {
    let mut directory = root.clone();
    let mut names = relative.split('/').peekable();
    while let Some(name) = names.next() {
        if name.is_empty() || name == "." || name == ".." {
            return false;
        }
        match directory.entry_kind(Path::new(name)) {
            Ok(crate::directory::FileType::Symlink) => return false,
            Ok(crate::directory::FileType::Directory) if names.peek().is_some() => {
                match directory.child(Path::new(name), false) {
                    Ok(child) => directory = child,
                    Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                        return names.all(|part| !part.is_empty() && part != "." && part != "..");
                    }
                    Err(_) => return false,
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return names.all(|part| !part.is_empty() && part != "." && part != "..");
            }
            _ if names.peek().is_some() => {
                return names.all(|part| !part.is_empty() && part != "." && part != "..");
            }
            _ => {}
        }
    }
    true
}

/// The title a renamed document's line says where the person changed it
/// from the one the file last showed, and it is not the name's.
fn typed_title(
    bound: &state::Bound,
    document: &document::Document,
    retitle: &Retitle,
) -> Option<String> {
    let typed = document.front.get(&retitle.field)?.as_str()?;
    let shown = bound
        .presentation
        .as_ref()
        .and_then(|agreed| agreed.front().get(&retitle.field))
        .and_then(Value::as_str);
    (shown != Some(typed) && !typed.trim().is_empty() && typed != retitle.title)
        .then(|| typed.to_string())
}

#[cfg(test)]
mod answered_tests;
#[cfg(all(test, unix))]
mod displaced_tests;
#[cfg(all(test, unix))]
mod forget_tests;
#[cfg(test)]
mod form_tests;
#[cfg(all(test, unix))]
mod gone_peer_tests;
#[cfg(test)]
mod held_links_tests;
#[cfg(test)]
mod held_tests;
#[cfg(test)]
mod quiet_watch_tests;
#[cfg(test)]
mod reclaim_tests;
#[cfg(test)]
mod refused_edge_tests;
#[cfg(test)]
mod relink_tests;
#[cfg(test)]
mod same_name_tests;
#[cfg(test)]
mod scoped_pass_tests;
#[cfg(all(test, unix))]
mod upgraded_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// A move queued before its edge was damaged still names the edge's type,
    /// which is all the folder pass needs of the edge.
    #[test]
    fn a_move_of_an_edge_whose_stored_properties_cannot_be_read_still_names_its_type() {
        use crate::model::{Draft, EdgeDraft, EdgeEdit};
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path().join("copy.db"), None).unwrap();
        let note = |title: &str| {
            core.create_item(&Draft {
                r#type: "core.note".into(),
                properties: serde_json::json!({ "title": title, "body": "" })
                    .as_object()
                    .unwrap()
                    .clone(),
                ..Default::default()
            })
            .unwrap()
            .item_id
            .unwrap()
        };
        let (from, to, other) = (note("from"), note("to"), note("other"));
        let edge = core
            .create_edge(&EdgeDraft {
                from_id: from,
                to_id: to.clone(),
                edge_type: "parent-of".into(),
                ..Default::default()
            })
            .unwrap()
            .edge_id
            .unwrap();
        let moved = core
            .update_edge(
                &edge,
                &EdgeEdit {
                    from_id: Some(other),
                    base_version: Some(0),
                    ..EdgeEdit::default()
                },
            )
            .unwrap()
            .unwrap();
        let bound = state::Bound {
            path: "to.md".into(),
            item_id: to,
            identity: None,
            content_hash: "hash".into(),
            presentation: None,
            blob: None,
            written_hash: None,
            links: Vec::new(),
            embeds: Vec::new(),
            lines: Vec::new(),
            edit_line: None,
            held: None,
            own: None,
            writes: Default::default(),
        };
        let conn = core.conn().unwrap();
        // The witness: the readable edge names its type.
        let line = moved_line(&conn, &moved, &bound).unwrap().unwrap();
        assert_eq!(line.to.edge_type, "parent-of");

        conn.execute(
            "UPDATE edges SET properties = '{\"a\":' WHERE id = ?1",
            [&edge],
        )
        .unwrap();
        let line = moved_line(&conn, &moved, &bound).unwrap().unwrap();
        assert_eq!(line.to.edge_type, "parent-of");
    }

    #[cfg(unix)]
    #[test]
    fn a_large_walk_keeps_descriptors_available() {
        // Names the file the child writes once it has run to its end, so a
        // filter that matches no test cannot pass as a clean exit.
        const CHILD: &str = "MARFA_TEST_LARGE_WALK_CHILD";
        let Some(marker) = std::env::var_os(CHILD) else {
            let scratch = tempfile::tempdir().unwrap();
            let marker = scratch.path().join("ran");
            let output = std::process::Command::new("sh")
                .args(["-c", "ulimit -n 128; exec \"$@\"", "large-walk"])
                .arg(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "folder::tests::a_large_walk_keeps_descriptors_available",
                    "--nocapture",
                ])
                .env(CHILD, &marker)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                marker.exists(),
                "the child exited cleanly without running the walk, so its test \
                 filter matches no test\n{}",
                String::from_utf8_lossy(&output.stdout)
            );
            return;
        };
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        for at in 0..256 {
            std::fs::write(root.join(format!("note-{at}.md")), "original note").unwrap();
        }
        let directory = Directory::open(&root).unwrap();
        let mut walked = Walked::default();
        walk(
            &root,
            &root,
            &directory,
            &Lists::new(&[], &[]).unwrap(),
            &mut walked,
        );
        let readable = walked
            .opened
            .values()
            .filter(|captured| captured.read().is_ok())
            .count();
        let root_present = Directory::open(&root).is_ok();
        assert_eq!(
            (walked.opened.len(), readable, root_present),
            (256, 256, true)
        );
        drop(walked);
        let mut ended = std::process::Command::new("true").spawn().unwrap();
        let gone = ended.id();
        ended.wait().unwrap();
        for at in 0..256 {
            let child = root.join(format!("child-{at}"));
            std::fs::create_dir(&child).unwrap();
            std::fs::write(child.join("note.md"), "original note").unwrap();
            std::fs::write(child.join(format!(".marfa-{gone}-0.tmp")), "unfinished").unwrap();
        }
        let mut walked = Walked::default();
        walk(
            &root,
            &root,
            &directory,
            &Lists::new(&[], &[]).unwrap(),
            &mut walked,
        );
        assert_eq!(walked.opened.len(), 512);
        assert_eq!(walked.left.len(), 256);
        for captured in walked.opened.values() {
            assert_eq!(captured.read().unwrap(), b"original note");
        }
        for (route, name) in &walked.left {
            route.open().unwrap().unlink(name).unwrap();
        }
        assert!(Directory::open(&root).is_ok());
        std::fs::write(marker, "ran").unwrap();
    }

    #[test]
    fn a_walk_refuses_replaced_children_and_reads_restored_originals() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let child = root.join("child");
        std::fs::create_dir(&child).unwrap();
        std::fs::write(child.join("note.md"), "original").unwrap();
        let directory = Directory::open(&root).unwrap();
        let mut walked = Walked::default();
        walk(
            &root,
            &root,
            &directory,
            &Lists::new(&[], &[]).unwrap(),
            &mut walked,
        );
        let captured = &walked.opened[&child.join("note.md")];
        assert_eq!(captured.read().unwrap(), b"original");
        std::fs::rename(&child, root.join("original")).unwrap();
        std::fs::create_dir(&child).unwrap();
        std::fs::write(child.join("note.md"), "replacement").unwrap();
        assert!(captured.read().is_err());
        std::fs::rename(&child, root.join("replacement")).unwrap();
        std::fs::rename(root.join("original"), &child).unwrap();
        assert_eq!(captured.read().unwrap(), b"original");
        std::fs::rename(child.join("note.md"), child.join("original.md")).unwrap();
        std::fs::write(child.join("note.md"), "replacement file").unwrap();
        assert!(captured.read().is_err());
        assert_eq!(
            std::fs::read(root.join("replacement/note.md")).unwrap(),
            b"replacement"
        );
    }

    #[test]
    fn reopened_identity_requires_a_known_nonzero_birth_time() {
        assert!(same_birth(Some(1), Some(1)));
        assert!(!same_birth(Some(1), Some(2)));
        assert!(!same_birth(None, None));
        assert!(!same_birth(Some(0), Some(0)));
        assert!(require_birth(Some(1)).is_ok());
        assert_eq!(
            require_birth(None).unwrap_err().kind(),
            std::io::ErrorKind::Unsupported
        );
        assert_eq!(
            require_birth(Some(0)).unwrap_err().kind(),
            std::io::ErrorKind::Unsupported
        );
    }

    #[test]
    fn a_binary_changed_after_walking_waits_for_settling() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let path = root.join("file.bin");
        std::fs::write(&path, b"original").unwrap();
        let directory = Directory::open(&root).unwrap();
        let mut walked = Walked::default();
        walk(
            &root,
            &root,
            &directory,
            &Lists::new(&[], &[]).unwrap(),
            &mut walked,
        );
        let captured = &walked.opened[&path];
        let settle = Duration::from_millis(200);
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        let settled = loop {
            if let Some(bytes) = captured.read_settled(Some(settle)).unwrap() {
                break bytes;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(settled, b"original".to_vec());
        // A run stalled for the whole window between the two calls reads the
        // file, rightly, so the write is tried again.
        while {
            std::fs::write(&path, b"still writing").unwrap();
            captured.read_settled(Some(settle)).unwrap().is_some()
        } {
            assert!(std::time::Instant::now() < deadline);
        }
    }

    #[test]
    fn a_file_is_judged_at_the_stat_and_not_later() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let path = root.join("file.bin");
        std::fs::write(&path, b"still writing").unwrap();
        let directory = Directory::open(&root).unwrap();
        let mut walked = Walked::default();
        walk(
            &root,
            &root,
            &directory,
            &Lists::new(&[], &[]).unwrap(),
            &mut walked,
        );
        let captured = &walked.opened[&path];
        let changed = changed_at(&captured.metadata.borrow()).unwrap();
        let settle = Duration::from_millis(100);
        captured.looked.set((changed, changed));
        std::thread::sleep(settle * 2);
        assert!(
            captured.changed_within(settle),
            "time spent since the stat counted as the file being quiet"
        );
        captured.looked.set((changed + settle, changed + settle));
        assert!(!captured.changed_within(settle));
    }

    #[test]
    fn a_change_is_measured_from_before_the_stat() {
        let settle = Duration::from_millis(250);
        let changed = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let millis = Duration::from_millis;
        let at = |before: Duration, after: Duration| {
            within_settle(changed, changed + before, changed + after, settle)
        };
        assert!(at(millis(0), millis(0)));
        assert!(at(millis(249), millis(10_000)));
        assert!(!at(millis(250), millis(250)));
        // During the stat: the clock read before it is older than the stamp.
        let during = |after: SystemTime| within_settle(changed, changed - millis(5), after, settle);
        assert!(during(changed + millis(5)));
        assert!(during(changed));
        // Beyond the stat: another clock's stamp does not hold the file.
        assert!(!during(changed - millis(1)));
    }

    thread_local! {
        /// How many times this thread's scans built a document from a file.
        pub(super) static DOCUMENTS_READ: std::cell::Cell<usize> =
            const { std::cell::Cell::new(0) };
    }

    fn documents_read() -> usize {
        DOCUMENTS_READ.with(std::cell::Cell::get)
    }

    thread_local! {
        /// How many files this thread's walks opened and took the metadata of.
        pub(super) static FILES_CAPTURED: std::cell::Cell<usize> =
            const { std::cell::Cell::new(0) };
        /// How many files this thread's scans read the bytes of.
        pub(super) static FILES_READ: std::cell::Cell<usize> =
            const { std::cell::Cell::new(0) };
    }

    thread_local! {
        /// How many times this thread rendered an item's file.
        pub(super) static RENDERED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// How many files this thread rendered since the last call.
    pub(super) fn rendered() -> usize {
        RENDERED_ITEMS.with(|rendered| rendered.borrow_mut().clear());
        RENDERED.with(|rendered| rendered.replace(0))
    }

    thread_local! {
        /// The items whose file this thread rendered.
        pub(super) static RENDERED_ITEMS: RefCell<std::collections::BTreeSet<String>> =
            const { RefCell::new(std::collections::BTreeSet::new()) };
    }

    /// The items whose file this thread rendered since the last call.
    pub(super) fn rendered_items() -> std::collections::BTreeSet<String> {
        RENDERED.with(|rendered| rendered.set(0));
        RENDERED_ITEMS.with(|rendered| std::mem::take(&mut *rendered.borrow_mut()))
    }

    thread_local! {
        /// How many times this thread walked another folder's directory.
        pub(super) static PEERS_WALKED: std::cell::Cell<usize> =
            const { std::cell::Cell::new(0) };
    }

    /// How many times this thread walked another folder's directory since
    /// the last call.
    pub(super) fn peers_walked() -> usize {
        PEERS_WALKED.with(|walked| walked.replace(0))
    }

    /// A folder over a fresh directory, with a copy that holds its settings.
    pub(super) fn scanned_folder() -> (ScannedDir, Folder) {
        scanned_folder_with(serde_json::json!({ "query": {} }), None)
    }

    /// A scanned folder's directory, with the registry of its own the test
    /// lists its folders in, so no two tests share one.
    pub(super) struct ScannedDir {
        dir: tempfile::TempDir,
        _registry: registry::tests::OwnRegistry,
    }

    impl std::ops::Deref for ScannedDir {
        type Target = tempfile::TempDir;

        fn deref(&self) -> &tempfile::TempDir {
            &self.dir
        }
    }

    /// The same, with these settings and, where given, these types in the
    /// copy's catalog.
    pub(super) fn scanned_folder_with(
        settings: Value,
        types: Option<Value>,
    ) -> (ScannedDir, Folder) {
        let (_, registry) = registry::tests::own_registry();
        let (dir, folder) = folder_with("01a00000-0000-7000-8000-000000000001", settings, types);
        (
            ScannedDir {
                dir,
                _registry: registry,
            },
            folder,
        )
    }

    /// A folder over a fresh directory, listed in the registry this thread
    /// already has, whose copy holds the folder item `id` with `settings`.
    pub(super) fn folder_with(
        id: &str,
        settings: Value,
        types: Option<Value>,
    ) -> (tempfile::TempDir, Folder) {
        let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let folder = folder_over(dir.path(), id, settings, types);
        (dir, folder)
    }

    /// A folder over `dir`, whatever files it already holds, with a fresh
    /// copy that holds the folder item `id` with `settings`.
    fn folder_over(dir: &Path, id: &str, settings: Value, types: Option<Value>) -> Folder {
        let state = dir.join(STATE_DIR);
        std::fs::create_dir_all(&state).unwrap();
        let core = Core::open(state.join("core.sqlite"), None).unwrap();
        if let Some(types) = types {
            let mut catalog = marfa_rules::builtin::catalog().unwrap();
            catalog
                .types
                .extend(serde_json::from_value::<Vec<marfa_rules::wire::WireType>>(types).unwrap());
            crate::store::replace_catalog(&core.conn().unwrap(), &catalog).unwrap();
        }
        crate::store::upsert_item(
            &core.conn().unwrap(),
            &crate::store::testing::wire_item(
                id,
                "system.folder",
                "active",
                "2026-01-01T00:00:00Z",
                settings,
            ),
            None,
            &Default::default(),
        )
        .unwrap();
        settings_file::bind(&core, id).unwrap();
        drop(core);
        Folder::open(dir, None).unwrap()
    }

    /// Holds `settings` in the copy's folder row, and the slice they ask in
    /// its meta, as a hydration under them leaves it.
    pub(super) fn settled_under(folder: &Folder, settings: Value) {
        let conn = folder.core.conn().unwrap();
        crate::store::upsert_item(
            &conn,
            &crate::store::testing::wire_item(
                &folder.folder,
                "system.folder",
                "active",
                "2026-01-01T00:00:00Z",
                settings,
            ),
            None,
            &Default::default(),
        )
        .unwrap();
        crate::store::pin(&conn, &folder.folder).unwrap();
        drop(conn);
        let asked = folder.settings().unwrap();
        let conn = folder.core.conn().unwrap();
        let edge_types = EdgeTypes::load(&conn).unwrap();
        let whole = whole_edge_types(&asked, &edge_types, &crate::catalog::load(&conn).unwrap());
        for (key, value) in [
            (
                crate::store::META_SLICE_TYPES,
                serde_json::to_string(&asked.slice_types()).unwrap(),
            ),
            (crate::store::META_SLICE_TIER, asked.tier().to_string()),
            (
                crate::store::META_SLICE_EDGE_TYPES,
                serde_json::to_string(&whole).unwrap(),
            ),
            (crate::store::META_EVENT_CURSOR, "10".into()),
            (crate::reach::FENCE, "a".repeat(64)),
            (crate::store::META_INSTANCE_ID, "instance".into()),
        ] {
            crate::store::meta_set(&conn, key, &value).unwrap();
        }
        match asked.copy_query().unwrap() {
            Some(query) => crate::store::meta_set(
                &conn,
                crate::store::META_SLICE_QUERY,
                &serde_json::to_string(&query).unwrap(),
            )
            .unwrap(),
            None => {
                crate::store::meta_delete(&conn, crate::store::META_SLICE_QUERY).unwrap();
            }
        }
    }

    fn settings_now(folder: &Folder, settings: Value) {
        let conn = folder.core.conn().unwrap();
        crate::store::upsert_item(
            &conn,
            &crate::store::testing::wire_item(
                &folder.folder,
                "system.folder",
                "active",
                "2026-01-01T00:00:00Z",
                settings,
            ),
            None,
            &Default::default(),
        )
        .unwrap();
    }

    /// `folder-setup/copy-query-change-hydrates`: what the copy holds follows the
    /// query's states and filter, and not a `beneath` the copy cannot narrow
    /// by or the same states named in another order.
    #[test]
    fn the_copy_moves_with_the_query_it_holds() {
        let (_dir, folder) = scanned_folder();
        let base = serde_json::json!({ "query": { "types": ["core.note"] } });
        let with = |query: Value| {
            let mut settings = base.clone();
            for (key, value) in query.as_object().unwrap() {
                settings["query"][key] = value.clone();
            }
            settings
        };
        // The witness: settings the copy was built under have not moved it.
        settled_under(&folder, base.clone());
        assert!(!folder.slice_moved().unwrap());
        for (asked, moves) in [
            (with(serde_json::json!({ "state": ["active"] })), true),
            (
                with(serde_json::json!({ "filter": "tags contains \"work\"" })),
                true,
            ),
            (
                with(serde_json::json!({ "state": ["archived", "active"] })),
                false,
            ),
            // The copy holds only the subtree, so a store narrowed before
            // the copy took `beneath` hydrates again.
            (
                with(serde_json::json!({ "beneath": "01a00000-0000-7000-8000-0000000000aa" })),
                true,
            ),
        ] {
            settled_under(&folder, base.clone());
            settings_now(&folder, asked.clone());
            assert_eq!(folder.slice_moved().unwrap(), moves, "{asked}");
        }
        let work = with(serde_json::json!({ "filter": "tags contains \"work\"" }));
        settled_under(&folder, work.clone());
        assert!(!folder.slice_moved().unwrap());
        settings_now(
            &folder,
            with(serde_json::json!({ "filter": "tags contains \"home\"" })),
        );
        assert!(folder.slice_moved().unwrap());
        settings_now(&folder, base);
        assert!(
            folder.slice_moved().unwrap(),
            "widening the query did not move it"
        );
    }

    #[test]
    fn a_scanned_file_item_is_bound_with_no_text_copy_of_its_bytes() {
        let (dir, folder) = scanned_folder();
        // Lone continuation bytes, none of them UTF-8, so a lossy decode
        // would triple them.
        let binary: Vec<u8> = (0..1 << 20).map(|at| 0x80 | (at % 64) as u8).collect();
        std::fs::write(dir.path().join("archive.bin"), &binary).unwrap();
        std::fs::write(dir.path().join("table.csv"), "a,b\n1,2\n".repeat(1 << 16)).unwrap();
        std::fs::write(dir.path().join("note.md"), "a note\n").unwrap();
        let report = folder.scan().unwrap();
        assert_eq!(report.created, 3, "{report:?}");
        let conn = folder.core.conn().unwrap();
        let bound = |path: &str| state::bound_at(&conn, path).unwrap().unwrap();
        // The witness: a document's binding holds its presentation.
        assert!(bound("note.md").presentation.is_some());
        for path in ["archive.bin", "table.csv"] {
            let bound = bound(path);
            assert!(
                bound.presentation.is_none(),
                "{path} is bound with a text copy of its bytes"
            );
            assert!(bound.held.is_none(), "{path} is held: {:?}", bound.held);
        }
        let stored: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(LENGTH(presentation)), 0) FROM folder_files",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(stored < 1024, "the bindings hold {stored} bytes of text");
    }

    #[test]
    fn a_file_item_renamed_to_a_document_name_stays_a_file_item_and_is_not_decoded() {
        // Lone continuation bytes, none of them UTF-8.
        let binary: Vec<u8> = (0..1 << 16).map(|at| 0x80 | (at % 64) as u8).collect();
        for name in ["archive.md", "archive.markdown", "archive.txt"] {
            let (dir, folder) = scanned_folder();
            std::fs::write(dir.path().join("archive.bin"), &binary).unwrap();
            // The witness: a note's rename does build its document.
            std::fs::write(dir.path().join("note.md"), "a note\n").unwrap();
            assert_eq!(folder.scan().unwrap().created, 2);
            let item = |path: &str| {
                state::bound_at(&folder.core.conn().unwrap(), path)
                    .unwrap()
                    .unwrap_or_else(|| panic!("{path} is not bound"))
                    .item_id
            };
            let (file_item, note_item) = (item("archive.bin"), item("note.md"));

            std::fs::rename(dir.path().join("note.md"), dir.path().join("moved.md")).unwrap();
            let before = documents_read();
            assert_eq!(folder.scan().unwrap().renamed, 1);
            assert!(
                documents_read() > before,
                "a note's rename read no document"
            );

            std::fs::rename(dir.path().join("archive.bin"), dir.path().join(name)).unwrap();
            let before = documents_read();
            let report = folder.scan().unwrap();
            assert_eq!(
                documents_read(),
                before,
                "{name} was read as a document though its item is bytes"
            );
            assert_eq!(report.renamed, 1, "{name}: {report:?}");
            assert!(report.flagged.is_empty(), "{name}: {:?}", report.flagged);
            assert!(report.warnings.is_empty(), "{name}: {:?}", report.warnings);
            assert_eq!(item("moved.md"), note_item);
            let held = folder.core.get(&file_item).unwrap().unwrap();
            let conn = folder.core.conn().unwrap();
            assert!(bytes_of(&held, &crate::catalog::load(&conn).unwrap()).is_some());
            assert!(state::bound_at(&conn, "archive.bin").unwrap().is_none());
            let bound = state::bound_at(&conn, name).unwrap().expect(name);
            assert_eq!(bound.item_id, file_item, "{name} lost its item");
            assert!(bound.held.is_none(), "{name} is held: {:?}", bound.held);
            assert!(
                bound.presentation.is_none(),
                "{name} is bound with a text copy"
            );
            assert_eq!(bound.content_hash, state::hash(&binary));
        }
    }

    #[test]
    fn a_file_item_at_a_document_name_is_sent_as_bytes_whatever_they_hold() {
        // Valid UTF-8, each a block that does not parse as frontmatter.
        for (label, edited) in [
            ("unclosed list", "---\ntitle: [unclosed\n---\nbody\n"),
            ("duplicate key", "---\ntitle: a\ntitle: b\n---\nbody\n"),
            ("unterminated quote", "---\ntitle: 'x\n---\nbody\n"),
        ] {
            let (dir, folder) = scanned_folder();
            std::fs::write(dir.path().join("archive.bin"), [0x80; 4096]).unwrap();
            // The witness: a note with the same bytes is held.
            std::fs::write(dir.path().join("note.md"), "a note\n").unwrap();
            assert_eq!(folder.scan().unwrap().created, 2);
            std::fs::write(dir.path().join("note.md"), edited).unwrap();
            let report = folder.scan().unwrap();
            let flagged = |report: &ScanReport, path: &str| {
                report.flagged.iter().any(|flagged| flagged.path == path)
            };
            assert!(flagged(&report, "note.md"), "{label}: {report:?}");

            std::fs::rename(dir.path().join("archive.bin"), dir.path().join("notes.md")).unwrap();
            let report = folder.scan().unwrap();
            assert_eq!(report.renamed, 1, "{label}: {report:?}");
            let item_id = {
                let conn = folder.core.conn().unwrap();
                let bound = state::bound_at(&conn, "notes.md").unwrap().unwrap();
                assert!(bound.held.is_none(), "{label}: {:?}", bound.held);
                bound.item_id
            };

            std::fs::write(dir.path().join("notes.md"), edited).unwrap();
            let report = folder.scan().unwrap();
            assert!(!flagged(&report, "notes.md"), "{label}: {report:?}");
            assert_eq!(report.updated, 1, "{label}: {report:?}");
            let conn = folder.core.conn().unwrap();
            let bound = state::bound_at(&conn, "notes.md").unwrap().unwrap();
            assert_eq!(bound.item_id, item_id, "{label}");
            assert!(bound.held.is_none(), "{label}: {:?}", bound.held);
            assert_eq!(
                bound.content_hash,
                state::hash(edited.as_bytes()),
                "{label}"
            );
            assert!(bound.presentation.is_none(), "{label}");
        }
    }

    #[test]
    fn a_document_that_is_not_utf8_is_held_and_keeps_its_item_by_its_id_line() {
        let (dir, folder) = scanned_folder();
        std::fs::write(dir.path().join("note.md"), "a note\n").unwrap();
        assert_eq!(folder.scan().unwrap().created, 1);
        let item_id = {
            let conn = folder.core.conn().unwrap();
            state::bound_at(&conn, "note.md").unwrap().unwrap().item_id
        };
        // Latin-1, as an older editor saves it, moved to another name.
        let mut latin1 = format!("---\nmarfa_id: {item_id}\n---\ncaf").into_bytes();
        latin1.extend([0xe9, b'\n']);
        // Much more of it is not text than the id line is.
        latin1.extend((0..1 << 16).map(|at| 0x80 | (at % 64) as u8));
        std::fs::remove_file(dir.path().join("note.md")).unwrap();
        std::fs::write(dir.path().join("cafe.md"), &latin1).unwrap();
        std::fs::write(dir.path().join("dump.txt"), &latin1).unwrap();
        std::fs::write(
            dir.path().join("wide.txt"),
            "wide\n"
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>(),
        )
        .unwrap();
        let before = documents_read();
        let report = folder.scan().unwrap();
        assert_eq!(documents_read(), before);
        let mut flagged: Vec<(&str, &str)> = report
            .flagged
            .iter()
            .map(|flagged| (flagged.path.as_str(), flagged.flag))
            .collect();
        flagged.sort_unstable();
        assert_eq!(
            flagged,
            [
                ("cafe.md", "encoding"),
                ("dump.txt", "encoding"),
                ("wide.txt", "encoding")
            ],
            "{report:?}"
        );
        let reasons: HashMap<&str, &str> = report
            .flagged
            .iter()
            .map(|flagged| (flagged.path.as_str(), flagged.reason.as_str()))
            .collect();
        assert_eq!(reasons["cafe.md"], NOT_UTF8);
        assert_eq!(reasons["dump.txt"], NOT_UTF8);
        assert_eq!(reasons["wide.txt"], HOLDS_NUL);
        assert_eq!((report.created, report.updated), (0, 0), "{report:?}");
        let conn = folder.core.conn().unwrap();
        let bound = state::bound_at(&conn, "cafe.md").unwrap().unwrap();
        assert_eq!(
            bound.item_id, item_id,
            "the id line no longer names its item"
        );
        assert_eq!(
            bound.held.as_deref(),
            Some(format!("{}{NOT_UTF8}", state::UNREADABLE).as_str())
        );
        assert!(state::bound_at(&conn, "note.md").unwrap().is_none());
        for path in ["dump.txt", "wide.txt"] {
            assert!(state::bound_at(&conn, path).unwrap().is_none(), "{path}");
        }
    }

    #[test]
    fn a_file_item_at_a_document_name_gets_no_size_warning() {
        // 200 KB of control characters, each sent as six: past the limit.
        let valid = "\u{1}".repeat(200_000);
        // Lone continuation bytes, each three as replacement characters.
        let invalid: Vec<u8> = vec![0x80; 400_000];
        for (name, bytes) in [("big.md", valid.as_bytes()), ("big.txt", &invalid)] {
            let (dir, folder) = scanned_folder_with(
                serde_json::json!({ "query": {}, "defaults": { "type": "user.large_text" } }),
                Some(serde_json::json!([
                    {
                        "id": "user.large_text",
                        "display_hints": { "title_field": "title", "body_field": "body" },
                        "fields": {
                            "title": { "type": "string" },
                            "body": { "type": "string", "max_length": 1_000_000 },
                        },
                    },
                ])),
            );
            std::fs::write(dir.path().join("big.bin"), bytes).unwrap();
            // The witness: a note this size is warned of.
            std::fs::write(dir.path().join("note.md"), &valid).unwrap();
            let report = folder.scan().unwrap();
            assert_eq!(report.created, 2, "{report:?}");
            let warned: Vec<&str> = report.warnings.iter().map(|w| w.path.as_str()).collect();
            assert_eq!(warned, ["note.md"], "{name}: {report:?}");

            std::fs::rename(dir.path().join("big.bin"), dir.path().join(name)).unwrap();
            let report = folder.scan().unwrap();
            assert_eq!(report.renamed, 1, "{name}: {report:?}");
            assert!(report.warnings.is_empty(), "{name}: {:?}", report.warnings);
            // Edited at the document name, it still goes up as bytes.
            std::fs::write(dir.path().join(name), [bytes, b"."].concat()).unwrap();
            let report = folder.scan().unwrap();
            assert_eq!(report.updated, 1, "{name}: {report:?}");
            assert!(report.warnings.is_empty(), "{name}: {:?}", report.warnings);
        }
    }

    #[test]
    fn a_file_item_emptied_at_a_document_name_waits_and_fails_no_scan() {
        for name in ["notes.md", "notes.markdown", "notes.txt"] {
            let (dir, folder) = scanned_folder();
            let bytes = vec![0x82; 4096];
            std::fs::write(dir.path().join("archive.bin"), &bytes).unwrap();
            std::fs::write(dir.path().join("note.md"), "a note\n").unwrap();
            assert_eq!(folder.scan().unwrap().created, 2, "{name}");
            std::fs::rename(dir.path().join("archive.bin"), dir.path().join(name)).unwrap();
            assert_eq!(folder.scan().unwrap().renamed, 1, "{name}");
            let held = |folder: &Folder| {
                state::bound_at(&folder.core.conn().unwrap(), name)
                    .unwrap()
                    .unwrap_or_else(|| panic!("{name} is not bound"))
            };
            let bound = held(&folder);

            // An editor empties the file before it writes. The witnesses: a
            // note emptied is sent empty, and a new file in the same scan is
            // sent.
            std::fs::write(dir.path().join(name), b"").unwrap();
            std::fs::write(dir.path().join("note.md"), "").unwrap();
            std::fs::write(dir.path().join("witness.bin"), [7, 7, 1]).unwrap();
            let report = folder.scan().unwrap_or_else(|error| {
                panic!("{name}: an emptied file item failed the scan: {error}")
            });
            assert_eq!(
                (report.created, report.updated),
                (1, 1),
                "{name}: {report:?}"
            );
            assert!(report.flagged.is_empty(), "{name}: {:?}", report.flagged);
            assert!(report.skipped >= 1, "{name}: {report:?}");
            let waiting = held(&folder);
            assert_eq!(waiting.item_id, bound.item_id, "{name}");
            assert_eq!(waiting.content_hash, bound.content_hash, "{name}");
            assert!(waiting.held.is_none(), "{name}: {:?}", waiting.held);

            // Written whole, it goes up as the item's new bytes.
            let edited = [bytes.as_slice(), b"."].concat();
            std::fs::write(dir.path().join(name), &edited).unwrap();
            let report = folder.scan().unwrap();
            assert_eq!(report.updated, 1, "{name}: {report:?}");
            assert_eq!(held(&folder).content_hash, state::hash(&edited), "{name}");
        }
    }

    /// A file item at `notes.md` that has been moved to `moved.md`, and a new
    /// note written at `notes.md` in its place, before the next scan.
    fn note_where_a_file_item_was(note: &str) -> (ScannedDir, Folder, String) {
        let (dir, folder) = scanned_folder();
        std::fs::write(dir.path().join("archive.bin"), [0x83; 4096]).unwrap();
        assert_eq!(folder.scan().unwrap().created, 1);
        std::fs::rename(dir.path().join("archive.bin"), dir.path().join("notes.md")).unwrap();
        assert_eq!(folder.scan().unwrap().renamed, 1);
        let file_item = state::bound_at(&folder.core.conn().unwrap(), "notes.md")
            .unwrap()
            .unwrap()
            .item_id;
        std::fs::rename(dir.path().join("notes.md"), dir.path().join("moved.md")).unwrap();
        std::fs::write(dir.path().join("notes.md"), note).unwrap();
        (dir, folder, file_item)
    }

    #[test]
    fn a_new_note_where_a_moved_file_item_was_is_read_as_a_note() {
        let note = "---\ntitle: Fresh\ntags: [kept]\n---\nthe body\n![[y.png]]\n";
        let (dir, folder, file_item) = note_where_a_file_item_was(note);
        std::fs::write(dir.path().join("y.png"), [7, 7, 5]).unwrap();
        let report = folder.scan().unwrap();
        assert!(report.flagged.is_empty(), "{:?}", report.flagged);
        let bound = |path: &str| state::bound_at(&folder.core.conn().unwrap(), path).unwrap();
        let moved = bound("moved.md").unwrap();
        assert_eq!(moved.item_id, file_item, "the file item lost its file");
        assert!(moved.presentation.is_none() && moved.held.is_none());
        let fresh = bound("notes.md").unwrap();
        assert_ne!(fresh.item_id, file_item, "the new note took the file item");
        assert!(fresh.held.is_none(), "{:?}", fresh.held);
        let item = folder.core.get(&fresh.item_id).unwrap().unwrap();
        assert_eq!(item.r#type, "core.note");
        assert_eq!(
            item.properties.get("body").and_then(Value::as_str),
            Some("the body\n![[y.png]]\n"),
            "the new note was created without its body"
        );
        assert_eq!(
            item.properties.get("title").and_then(Value::as_str),
            Some("Fresh")
        );
        let text = std::fs::read_to_string(dir.path().join("notes.md")).unwrap();
        assert!(
            text.contains("title: Fresh") && text.contains("the body\n"),
            "the note's file lost its frontmatter or its body: {text}"
        );
        // The note's embed is followed, as any note's is.
        assert!(
            bound("y.png").is_some(),
            "an embed in the new note was not followed"
        );
    }

    #[test]
    fn a_note_that_takes_a_file_items_name_is_not_sent_as_its_bytes() {
        // A watch pass settles first; a plain scan does not.
        for watching in [true, false] {
            let (dir, folder) = scanned_folder();
            let bytes = vec![0x84; 4096];
            std::fs::write(dir.path().join("archive.bin"), &bytes).unwrap();
            std::fs::write(dir.path().join("note.md"), "a note\n").unwrap();
            assert_eq!(folder.scan().unwrap().created, 2);
            std::fs::rename(dir.path().join("archive.bin"), dir.path().join("notes.md")).unwrap();
            assert_eq!(folder.scan().unwrap().renamed, 1);
            let bound = |path: &str| state::bound_at(&folder.core.conn().unwrap(), path).unwrap();
            let file_item = bound("notes.md").unwrap();
            let note_item = bound("note.md").unwrap().item_id;
            assert_ne!(file_item.item_id, note_item);

            // The note's file, with its id line, written whole at another
            // path and put over the file item's file: a new inode at
            // `notes.md`. The note's old file is gone.
            let note = format!("---\nmarfa_id: {note_item}\n---\na note\n").into_bytes();
            std::fs::write(dir.path().join("note.tmp"), &note).unwrap();
            std::fs::rename(dir.path().join("note.tmp"), dir.path().join("notes.md")).unwrap();
            std::fs::remove_file(dir.path().join("note.md")).unwrap();

            let mut missing = 0;
            if watching {
                let report = folder
                    .scan_watching(true, Duration::from_secs(3600))
                    .unwrap();
                missing += report.missing;
                // A note is sent as soon as it is read, however new its file.
                assert!(report.settling.is_empty(), "{report:?}");
                assert_eq!(bound("notes.md").unwrap().item_id, note_item, "{report:?}");
            }
            let report = folder.scan().unwrap();
            missing += report.missing;
            assert_eq!(missing, 0, "watching {watching}: the note went missing");
            let now = bound("notes.md").unwrap();
            assert_eq!(now.item_id, note_item, "watching {watching}: {report:?}");
            assert!(now.held.is_none(), "watching {watching}: {:?}", now.held);
            assert_eq!(
                now.content_hash,
                state::hash(&note),
                "watching {watching}: the file is not the note"
            );
            let held = folder.core.get(&file_item.item_id).unwrap().unwrap();
            let item = folder.core.get(&note_item).unwrap().unwrap();
            let catalog = crate::catalog::load(&folder.core.conn().unwrap()).unwrap();
            assert!(bytes_of(&held, &catalog).is_some());
            assert_eq!(item.r#type, "core.note", "watching {watching}");
            assert_ne!(item.state, ItemState::Trashed, "watching {watching}");
            assert_eq!(
                item.properties.get("body").and_then(Value::as_str),
                Some("a note\n"),
                "watching {watching}: the note lost its body"
            );
        }
    }

    /// Settings whose default type takes a note of 200 KB, so a note past the
    /// size warning is created and warned of.
    fn large_text_folder() -> (ScannedDir, Folder) {
        scanned_folder_with(
            serde_json::json!({ "query": {}, "defaults": { "type": "user.large_text" } }),
            Some(serde_json::json!([
                {
                    "id": "user.large_text",
                    "display_hints": { "title_field": "title", "body_field": "body" },
                    "fields": {
                        "title": { "type": "string" },
                        "body": { "type": "string", "max_length": 1_000_000 },
                    },
                },
            ])),
        )
    }

    #[test]
    fn status_reads_a_file_item_at_a_document_name_as_its_item() {
        // Lone continuation bytes, none of them UTF-8.
        let binary: Vec<u8> = (0..4096).map(|at| 0x80 | (at % 64) as u8).collect();
        // 200 KB of control characters, each sent as six: past the warning.
        let large = "\u{1}".repeat(200_000);
        let mut latin1 = b"caf".to_vec();
        latin1.extend([0xe9, b'\n']);
        for ext in ["md", "markdown", "txt"] {
            let (dir, folder) = large_text_folder();
            let path = |name: &str| dir.path().join(name);
            std::fs::write(path("archive.bin"), &binary).unwrap();
            std::fs::write(path("large.bin"), &large).unwrap();
            assert_eq!(folder.scan().unwrap().created, 2, "{ext}");
            let (archive, big) = (format!("archive.{ext}"), format!("large.{ext}"));
            std::fs::rename(path("archive.bin"), path(&archive)).unwrap();
            std::fs::rename(path("large.bin"), path(&big)).unwrap();
            // The witnesses: a new document that is not UTF-8 is held, and a
            // new note this size is warned of.
            let cafe = format!("cafe.{ext}");
            std::fs::write(path(&cafe), &latin1).unwrap();
            std::fs::write(path("note.md"), &large).unwrap();

            // Before the scan that follows the renames, and after it.
            for when in ["renamed", "scanned"] {
                let status = folder.status().unwrap();
                let of = |name: &str| {
                    status
                        .files
                        .iter()
                        .find(|file| file.path == name)
                        .unwrap_or_else(|| panic!("{ext} {when}: no status for {name}"))
                        .clone()
                };
                for name in [&archive, &big] {
                    let file = of(name);
                    assert_ne!(file.status, "held", "{ext} {when}: {file:?}");
                    assert_eq!(file.flag, None, "{ext} {when}: {file:?}");
                    assert_eq!(file.warning, None, "{ext} {when}: {file:?}");
                }
                let held = of(&cafe);
                assert_eq!(
                    (held.status, held.flag),
                    ("held", Some("encoding")),
                    "{ext} {when}"
                );
                assert!(of("note.md").warning.is_some(), "{ext} {when}");
                if when == "renamed" {
                    let report = folder.scan().unwrap();
                    assert_eq!(report.renamed, 2, "{ext}: {report:?}");
                    let flagged: Vec<&str> =
                        report.flagged.iter().map(|f| f.path.as_str()).collect();
                    assert_eq!(flagged, [cafe.as_str()], "{ext}: {report:?}");
                }
            }
        }
    }

    #[test]
    fn a_file_item_at_a_document_name_waits_for_the_settle_window() {
        let settle = Duration::from_secs(3600);
        for name in ["notes.md", "notes.markdown", "notes.txt"] {
            let (dir, folder) = scanned_folder();
            let bytes = vec![0x85; 4096];
            std::fs::write(dir.path().join("archive.bin"), &bytes).unwrap();
            assert_eq!(folder.scan().unwrap().created, 1, "{name}");
            std::fs::rename(dir.path().join("archive.bin"), dir.path().join(name)).unwrap();
            assert_eq!(folder.scan().unwrap().renamed, 1, "{name}");
            let bound = |folder: &Folder| {
                state::bound_at(&folder.core.conn().unwrap(), name)
                    .unwrap()
                    .unwrap_or_else(|| panic!("{name} is not bound"))
            };
            let before = bound(&folder);

            // Still being written, in place. The witness: a file that is no
            // document, changed beside it, waits too.
            let edited = [bytes.as_slice(), b"."].concat();
            std::fs::write(dir.path().join(name), &edited).unwrap();
            std::fs::write(dir.path().join("witness.bin"), [7, 7, 6]).unwrap();
            let report = folder.scan_watching(true, settle).unwrap();
            let mut settling = report.settling.clone();
            settling.sort();
            assert_eq!(settling, [name, "witness.bin"], "{name}: {report:?}");
            assert_eq!(report.updated, 0, "{name}: {report:?}");
            let waiting = bound(&folder);
            assert_eq!(waiting.item_id, before.item_id, "{name}");
            assert_eq!(waiting.content_hash, before.content_hash, "{name}");

            // Settled, the next quick pass reads it.
            let report = folder.scan_watching(false, Duration::ZERO).unwrap();
            assert_eq!(report.updated, 1, "{name}: {report:?}");
            assert_eq!(bound(&folder).content_hash, state::hash(&edited), "{name}");
        }
    }

    #[test]
    fn a_new_note_where_a_moved_file_item_was_does_not_wait_for_the_settle_window() {
        let (dir, folder, file_item) = note_where_a_file_item_was("---\ntitle: Fresh\n---\nbody\n");
        let report = folder
            .scan_watching(true, Duration::from_secs(3600))
            .unwrap();
        assert!(
            !report.settling.iter().any(|path| path == "notes.md"),
            "{report:?}"
        );
        assert_eq!(report.created, 1, "{report:?}");
        let fresh = state::bound_at(&folder.core.conn().unwrap(), "notes.md")
            .unwrap()
            .expect("the new note is not bound");
        assert_ne!(fresh.item_id, file_item);
        assert_eq!(
            fresh.content_hash,
            state::hash(&std::fs::read(dir.path().join("notes.md")).unwrap())
        );
    }

    #[test]
    fn a_file_items_bytes_at_a_document_name_embed_nothing() {
        for name in ["notes.md", "notes.markdown"] {
            let (dir, folder) = scanned_folder_with(
                serde_json::json!({ "query": { "types": ["core.note", "core.file.audio"] } }),
                None,
            );
            let path = |file: &str| dir.path().join(file);
            std::fs::write(path("archive.mp3"), "![[x.png]]\n").unwrap();
            std::fs::write(path("x.png"), [7, 7, 7]).unwrap();
            let report = folder.scan().unwrap();
            assert_eq!(report.created, 1, "{name}: {report:?}");
            std::fs::rename(path("archive.mp3"), path(name)).unwrap();
            // The witness: a note's embed in the same scan is followed.
            std::fs::write(path("note.md"), "a note\n![[y.png]]\n").unwrap();
            std::fs::write(path("y.png"), [7, 7, 8]).unwrap();
            let report = folder.scan().unwrap();
            assert_eq!(report.renamed, 1, "{name}: {report:?}");
            let bound = |file: &str| state::bound_at(&folder.core.conn().unwrap(), file).unwrap();
            assert!(bound("y.png").is_some(), "{name}: {report:?}");
            assert!(
                bound("x.png").is_none(),
                "{name}: an embed in a file item's bytes was followed"
            );
            assert_eq!(report.created, 2, "{name}: {report:?}");
            assert!(report.embeds.is_empty(), "{name}: {:?}", report.embeds);
            let item = folder
                .core
                .get(&bound(name).unwrap().item_id)
                .unwrap()
                .unwrap();
            assert_eq!(item.r#type, "core.file.audio", "{name}");
        }
    }

    #[test]
    fn a_file_item_moved_from_a_document_name_is_followed_whatever_the_query_says() {
        // The witness first: from a name that is no document, the move is
        // followed though the query holds no type for `archive.bin`.
        for via in [None, Some("notes.md"), Some("notes.markdown")] {
            let (dir, folder) = scanned_folder_with(
                serde_json::json!({ "query": { "types": ["core.note", "core.file.audio"] } }),
                None,
            );
            let path = |file: &str| dir.path().join(file);
            std::fs::write(path("archive.mp3"), [7, 7, 7]).unwrap();
            assert_eq!(folder.scan().unwrap().created, 1, "{via:?}");
            let mut at = "archive.mp3";
            if let Some(via) = via {
                std::fs::rename(path(at), path(via)).unwrap();
                assert_eq!(folder.scan().unwrap().renamed, 1, "{via:?}");
                at = via;
            }
            let item_id = state::bound_at(&folder.core.conn().unwrap(), at)
                .unwrap()
                .unwrap()
                .item_id;
            std::fs::rename(path(at), path("archive.bin")).unwrap();
            let report = folder.scan().unwrap();
            assert_eq!(
                (report.renamed, report.missing),
                (1, 0),
                "{via:?}: {report:?}"
            );
            let bound = state::bound_at(&folder.core.conn().unwrap(), "archive.bin").unwrap();
            assert_eq!(bound.map(|bound| bound.item_id), Some(item_id), "{via:?}");
        }
    }

    #[test]
    fn a_file_without_birth_identity_makes_its_parent_inventory_incomplete() {
        let root = Path::new("root");
        let child = root.join("child");
        let mut complete = Walked::default();
        assert!(complete.file_birth(root, &child, Some(1)));
        assert!(!complete.passed_over("child/old-name.md"));
        assert!(!complete.incomplete());
        for birth in [None, Some(0)] {
            let mut partial = Walked::default();
            assert!(!partial.file_birth(root, &child, birth));
            assert!(partial.passed_over("child/old-name.md"));
            assert_eq!(partial.directories[0].flag, "unreadable");
            assert!(!partial.passed_over("elsewhere/note.md"));
            assert!(
                partial.incomplete(),
                "an unresolved move can start outside the unread subtree"
            );
        }
    }

    #[test]
    fn a_folder_another_process_holds_is_refused_before_it_is_worked() {
        let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let state = dir.path().join(STATE_DIR);
        std::fs::create_dir_all(&state).unwrap();
        let holder = Core::open(state.join("core.sqlite"), None).unwrap();
        settings_file::bind(&holder, "01a00000-0000-7000-8000-000000000001").unwrap();
        assert!(
            matches!(
                Folder::open(dir.path(), None),
                Err(CoreError::ReadingHandle)
            ),
            "a second opener was handed a folder to work beside the one holding it"
        );
        assert!(working(holder).is_ok());
    }

    #[test]
    fn a_folder_waiting_for_its_first_sync_refuses_every_step_that_writes_or_sends() {
        let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let state = dir.path().join(STATE_DIR);
        std::fs::create_dir_all(&state).unwrap();
        let core = Core::open(state.join("core.sqlite"), None).unwrap();
        settings_file::bind(&core, "01a00000-0000-7000-8000-000000000001").unwrap();
        drop(core);
        let folder = Folder::open(dir.path(), None).unwrap();
        assert!(
            !folder.awaiting_confirmation().unwrap(),
            "a store made without an add has never been asked"
        );
        folder.wait_for_confirmation().unwrap();
        assert!(folder.awaiting_confirmation().unwrap());

        assert!(matches!(folder.drain(), Err(CoreError::FirstSyncWaiting)));
        assert!(matches!(folder.pull(), Err(CoreError::FirstSyncWaiting)));
        assert!(matches!(
            folder.send_settings_edit(),
            Err(CoreError::FirstSyncWaiting)
        ));
        assert!(matches!(folder.restore(), Err(CoreError::FirstSyncWaiting)));
        let stop = AtomicBool::new(false);
        assert!(matches!(
            folder.watch(&stop, |_| Ok::<(), ()>(())),
            Err(WatchError::Core(CoreError::FirstSyncWaiting))
        ));

        // The witness: confirmed, the same calls are not refused for waiting.
        assert!(folder.confirm_first_sync().unwrap());
        assert!(!folder.confirm_first_sync().unwrap());
        assert!(!matches!(folder.pull(), Err(CoreError::FirstSyncWaiting)));
        assert!(!matches!(folder.drain(), Err(CoreError::FirstSyncWaiting)));
    }

    #[test]
    fn a_paused_directory_refuses_every_sync_and_watch_and_reports_it_until_it_resumes() {
        let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let state = dir.path().join(STATE_DIR);
        std::fs::create_dir_all(&state).unwrap();
        let core = Core::open(state.join("core.sqlite"), None).unwrap();
        settings_file::bind(&core, "01a00000-0000-7000-8000-000000000001").unwrap();
        drop(core);
        std::fs::write(dir.path().join("note.md"), "# Note\n").unwrap();
        let folder = Folder::open(dir.path(), None).unwrap();
        let paused =
            |error: std::result::Result<(), CoreError>| matches!(error, Err(CoreError::SyncPaused));
        let stop = AtomicBool::new(false);

        // The witness: before the pause none of these is refused for it.
        assert!(!folder.is_paused().unwrap());
        assert!(!paused(folder.pull().map(drop)));

        assert!(folder.pause_sync().unwrap());
        assert!(
            !folder.pause_sync().unwrap(),
            "a second pause changes nothing"
        );
        assert!(paused(folder.sync().map(drop)));
        assert!(paused(folder.send_only().map(drop)));
        assert!(paused(folder.pull().map(drop)));
        assert!(matches!(
            folder.watch(&stop, |_| Ok::<(), ()>(())),
            Err(WatchError::Core(CoreError::SyncPaused))
        ));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("note.md")).unwrap(),
            "# Note\n",
            "the pause leaves the directory as it was"
        );
        let reported = folder.observed_health().unwrap();
        assert!(
            reported
                .problems
                .iter()
                .any(|problem| problem.code == health::Code::Paused && problem.count == 1)
        );
        assert!(Folder::paused_at(dir.path()));
        drop(folder);

        // Kept in the directory's own store, so a new open still finds it.
        let folder = Folder::open(dir.path(), None).unwrap();
        assert!(folder.is_paused().unwrap());
        assert!(Folder::paused_at(dir.path()));

        assert!(folder.resume_sync().unwrap());
        assert!(
            !folder.resume_sync().unwrap(),
            "resuming a directory that runs changes nothing"
        );
        assert!(!paused(folder.pull().map(drop)));
        assert!(
            !folder
                .observed_health()
                .unwrap()
                .problems
                .iter()
                .any(|problem| problem.code == health::Code::Paused)
        );
        assert!(!Folder::paused_at(dir.path()));
    }

    #[test]
    fn a_folder_reports_the_directories_it_cannot_watch_until_it_can() {
        let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let state = dir.path().join(STATE_DIR);
        std::fs::create_dir_all(&state).unwrap();
        let core = Core::open(state.join("core.sqlite"), None).unwrap();
        settings_file::bind(&core, "01a00000-0000-7000-8000-000000000001").unwrap();
        drop(core);
        let folder = Folder::open(dir.path(), None).unwrap();
        let unwatched = |folder: &Folder| {
            folder.observed_health().and_then(|snapshot| {
                snapshot
                    .problems
                    .iter()
                    .find(|problem| problem.code == health::Code::Unwatched)
                    .map(|problem| problem.count)
            })
        };

        // The witness: a folder that watches everything reports none.
        folder.health_observe(false, true, None, None, false);
        assert_eq!(unwatched(&folder), None);

        folder
            .unwatched
            .store(3, std::sync::atomic::Ordering::SeqCst);
        folder.health_observe(false, true, None, None, false);
        assert_eq!(unwatched(&folder), Some(3));

        folder
            .unwatched
            .store(0, std::sync::atomic::Ordering::SeqCst);
        folder.health_observe(false, true, None, None, false);
        assert_eq!(unwatched(&folder), None);

        // A watch that ends leaves the stored report saying none.
        folder
            .unwatched
            .store(3, std::sync::atomic::Ordering::SeqCst);
        folder.health_observe(false, true, None, None, false);
        assert_eq!(
            unwatched(&folder),
            Some(3),
            "the witness: the report says so"
        );
        drop(watch::Uncounted(&folder));
        assert_eq!(unwatched(&folder), None);
    }

    /// A folder holding one bound note per name, scanned until the notes are
    /// at rest: the first scan binds each and writes its id line, the second
    /// takes in what the first wrote and records each file's size and time.
    fn settled_notes(names: &[&str]) -> (ScannedDir, Folder) {
        settled_notes_in(serde_json::json!({ "query": {} }), names)
    }

    /// `settled_notes` over a folder with these settings.
    fn settled_notes_in(settings: Value, names: &[&str]) -> (ScannedDir, Folder) {
        let (dir, folder) = scanned_folder_with(settings, None);
        for name in names {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, format!("---\ntitle: {name}\n---\nbody\n")).unwrap();
        }
        assert_eq!(folder.scan().unwrap().created, names.len());
        folder.scan().unwrap();
        (dir, folder)
    }

    /// Changes `body` to `edit` in the note at `path`, in place, so its size,
    /// time and identity are what the last read recorded. Only a pass that
    /// reads the file sees it.
    fn edit_unseen(path: &Path, edit: &str) {
        let before = std::fs::metadata(path).unwrap().modified().unwrap();
        let text = std::fs::read_to_string(path).unwrap();
        assert_eq!(edit.len(), "body".len());
        let text = text.replace("body", edit);
        let file = std::fs::File::options().write(true).open(path).unwrap();
        std::io::Write::write_all(&mut &file, text.as_bytes()).unwrap();
        file.set_modified(before).unwrap();
    }

    fn body_of(folder: &Folder, path: &str) -> String {
        let item_id = state::bound_at(&folder.core.conn().unwrap(), path)
            .unwrap()
            .unwrap()
            .item_id;
        let item = folder.core.get(&item_id).unwrap().unwrap();
        item.properties
            .get("body")
            .and_then(Value::as_str)
            .unwrap()
            .to_string()
    }

    // The settle time for `scan_watching`, which only a file that is not a
    // document waits on. No server answers in these tests, so a bound note
    // whose write is unanswered counts as `waiting`, not `unchanged`.
    pub(super) const QUICK: Duration = Duration::from_secs(3600);

    #[test]
    fn a_quick_pass_does_not_reread_an_unchanged_bound_document() {
        let (dir, folder) = settled_notes(&["a.md", "b.md"]);
        edit_unseen(&dir.path().join("a.md"), "bad1");
        let report = folder.scan_watching(false, QUICK).unwrap();
        assert_eq!(report.waiting, 2, "{report:?}");
        assert_eq!(report.updated + report.created + report.renamed, 0);
        assert!(body_of(&folder, "a.md").starts_with("body"));

        // The witness: a full pass over the same state reads the file and
        // takes the edit.
        let report = folder.scan_watching(true, QUICK).unwrap();
        assert_eq!(report.updated, 1, "{report:?}");
        assert!(body_of(&folder, "a.md").starts_with("bad1"));

        // So does a plain scan.
        edit_unseen(&dir.path().join("b.md"), "bad2");
        let report = folder.scan().unwrap();
        assert_eq!(report.updated, 1, "{report:?}");
        assert!(body_of(&folder, "b.md").starts_with("bad2"));
    }

    #[test]
    fn a_quick_pass_reads_a_file_whose_size_or_time_changed() {
        let (dir, folder) = settled_notes(&["a.md", "b.md", "c.md", "d.md"]);
        let path = |name: &str| dir.path().join(name);
        // a: another size.
        let mut text = std::fs::read_to_string(path("a.md")).unwrap();
        text.push_str("more\n");
        std::fs::write(path("a.md"), text).unwrap();
        // b: the same size and new bytes, with another time.
        edit_unseen(&path("b.md"), "bad1");
        let earlier =
            std::fs::metadata(path("b.md")).unwrap().modified().unwrap() - Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(path("b.md"))
            .unwrap()
            .set_modified(earlier)
            .unwrap();
        // c: unseen, as in the witness.
        edit_unseen(&path("c.md"), "bad2");
        let report = folder.scan_watching(false, QUICK).unwrap();
        assert_eq!(report.updated, 2, "{report:?}");
        assert_eq!(report.waiting, 2, "{report:?}");
        assert!(body_of(&folder, "a.md").contains("more"));
        assert!(body_of(&folder, "b.md").starts_with("bad1"));
        assert!(body_of(&folder, "c.md").starts_with("body"));
        assert!(body_of(&folder, "d.md").starts_with("body"));
    }

    #[test]
    fn a_quick_pass_finds_a_copy_of_a_bound_file_and_rereads_the_original() {
        let (dir, folder) = settled_notes(&["a.md", "b.md"]);
        let path = |name: &str| dir.path().join(name);
        // The copy names the item the original is bound to.
        let item_id = state::bound_at(&folder.core.conn().unwrap(), "a.md")
            .unwrap()
            .unwrap()
            .item_id;
        std::fs::write(
            path("copy.md"),
            format!("---\nmarfa_id: {item_id}\ntitle: a.md\n---\nbody\n"),
        )
        .unwrap();
        // Neither original changed in size or time, so only a read sees these.
        edit_unseen(&path("a.md"), "bad1");
        edit_unseen(&path("b.md"), "bad2");
        let report = folder.scan_watching(false, QUICK).unwrap();
        assert!(body_of(&folder, "b.md").starts_with("body"), "{report:?}");
        // The original was read: its edit was taken, and the copy was too.
        assert!(body_of(&folder, "a.md").starts_with("bad1"), "{report:?}");
        assert!(
            state::bound_at(&folder.core.conn().unwrap(), "copy.md")
                .unwrap()
                .is_some()
        );
        assert_eq!(
            (
                report.created,
                report.updated,
                report.renamed,
                report.waiting
            ),
            (1, 1, 0, 1),
            "{report:?}"
        );
    }

    /// A note a pull moved from `a.md` to `moved.md`, and an editor's save of
    /// its old buffer, with another body, at `a.md` in a new file.
    fn moved_note_with_a_stale_save() -> (ScannedDir, Folder, String) {
        moved_note_with_a_save("a.md", "a.md")
    }

    /// A note at `from` a pull moved to `moved.md`, and a save of its old
    /// buffer, with another body, at `save` in a new file.
    fn moved_note_with_a_save(from: &str, save: &str) -> (ScannedDir, Folder, String) {
        let (dir, folder) = settled_notes(&[from]);
        let item_id = bound_item(&folder, from).unwrap();
        moved_by_a_pull(&dir, &folder, &item_id, from, "moved.md");
        std::fs::write(dir.path().join(save), old_buffer(&item_id, from, "stal")).unwrap();
        (dir, folder, item_id)
    }

    /// A note naming `item_id` at a version older than its move, with
    /// `title` and `body`.
    fn old_buffer(item_id: &str, title: &str, body: &str) -> String {
        format!("---\nmarfa_id: {item_id}\nmarfa_version: 3\ntitle: {title}\n---\n{body}\n")
    }

    /// As a pull's move of the file bound at `from` to `to` leaves the folder.
    fn moved_by_a_pull(dir: &ScannedDir, folder: &Folder, item_id: &str, from: &str, to: &str) {
        std::fs::rename(dir.path().join(from), dir.path().join(to)).unwrap();
        let conn = folder.core.conn().unwrap();
        let bound = state::bound_at(&conn, from).unwrap().unwrap();
        state::unbind(&conn, from).unwrap();
        state::bind(
            &conn,
            &state::Bound {
                path: to.into(),
                ..bound
            },
        )
        .unwrap();
        state::set_moved_from(
            &conn,
            item_id,
            &state::MovedFrom {
                path: from.into(),
                version: 5,
            },
        )
        .unwrap();
    }

    /// Whether `dir` holds `one` and `other` as two files, as a volume that
    /// keeps their case or Unicode form apart does.
    fn keeps_apart(dir: &Path, one: &str, other: &str) -> bool {
        let probe = dir.join(one);
        std::fs::write(&probe, b"").unwrap();
        let apart = !dir.join(other).exists();
        std::fs::remove_file(probe).unwrap();
        apart
    }

    /// The two bindings an interrupted move leaves, with an optional landing.
    fn cut_off_move(landing: bool) -> (ScannedDir, Folder, String) {
        let (dir, folder) = settled_notes(&["a.md"]);
        let item_id = landed(&folder, "a.md");
        std::fs::create_dir(dir.path().join("z")).unwrap();
        std::fs::rename(dir.path().join("a.md"), dir.path().join("z/a.md")).unwrap();
        let conn = folder.core.conn().unwrap();
        let mut moved = state::bound_at(&conn, "a.md").unwrap().unwrap();
        moved.path = "z/a.md".into();
        if landing {
            moved.writes.landing = Some(state::Landing { before: None });
        }
        state::bind(&conn, &moved).unwrap();
        drop(conn);
        (dir, folder, item_id)
    }

    #[test]
    fn a_missing_path_whose_item_has_its_file_here_is_let_go_without_a_delete() {
        for landing in [false, true] {
            let (_dir, folder, item_id) = cut_off_move(landing);
            let report = folder.scan().unwrap();
            assert_eq!((report.missing, report.deleted), (0, 0), "{report:?}");
            let conn = folder.core.conn().unwrap();
            assert!(state::journaled(&conn).unwrap().is_empty(), "{landing}");
            let bound: Vec<_> = state::every_bound(&conn)
                .unwrap()
                .into_iter()
                .map(|bound| (bound.path, bound.item_id, bound.writes.landing))
                .collect();
            assert_eq!(bound, [("z/a.md".to_string(), item_id, None)], "{landing}");
        }
    }

    fn flagged_waiting(report: &ScanReport) -> Vec<(&str, &str)> {
        report
            .flagged
            .iter()
            .map(|flagged| (flagged.path.as_str(), flagged.flag))
            .collect()
    }

    fn read(dir: &Path, name: &str) -> Option<String> {
        std::fs::read_to_string(dir.join(name)).ok()
    }

    #[test]
    fn a_scan_that_writes_files_takes_a_save_at_the_path_a_file_was_moved_from() {
        let (dir, folder, item_id) = moved_note_with_a_stale_save();
        let save = read(dir.path(), "a.md").unwrap();
        let report = folder.scan().unwrap();
        assert_eq!((report.created, report.updated), (0, 1), "{report:?}");
        assert!(report.flagged.is_empty(), "{report:?}");
        // The save took the moved file's place; no file is left at the old path.
        assert_eq!(read(dir.path(), "a.md"), None);
        assert_eq!(read(dir.path(), "moved.md"), Some(save));
        let conn = folder.core.conn().unwrap();
        let bound: Vec<_> = state::every_bound(&conn)
            .unwrap()
            .into_iter()
            .map(|bound| (bound.path, bound.item_id))
            .collect();
        assert_eq!(bound, [("moved.md".to_string(), item_id.clone())]);
        // An old buffer taken is no edit of the moved file: the record stays.
        assert!(state::moved_from(&conn).unwrap().contains_key(&item_id));
        assert!(state::stale_waits(&conn).unwrap().is_empty());
        drop(conn);
        assert!(body_of(&folder, "moved.md").starts_with("stal"));
        assert_eq!(folder.scan().unwrap().missing, 0);
    }

    #[test]
    fn a_scan_that_keeps_files_leaves_a_save_at_the_old_path_for_the_scan_that_writes() {
        let (dir, folder, item_id) = moved_note_with_a_stale_save();
        let save = read(dir.path(), "a.md").unwrap();
        let moved = read(dir.path(), "moved.md").unwrap();
        let report = folder.scan_keeping_files().unwrap();
        assert_eq!(
            flagged_waiting(&report),
            [("a.md", "waiting")],
            "{report:?}"
        );
        assert_eq!(
            report.flagged[0].reason,
            "it is an old copy of moved.md, which a push that writes files takes"
        );
        assert_eq!((report.created, report.updated), (0, 0), "{report:?}");
        assert_eq!(read(dir.path(), "a.md"), Some(save.clone()));
        assert_eq!(read(dir.path(), "moved.md"), Some(moved));
        let conn = folder.core.conn().unwrap();
        // Held in this pass alone: no record keeps it, and no item is made.
        assert!(state::stale_waits(&conn).unwrap().is_empty());
        assert!(state::bound_at(&conn, "a.md").unwrap().is_none());
        assert!(state::moved_from(&conn).unwrap().contains_key(&item_id));
        drop(conn);
        assert!(body_of(&folder, "moved.md").starts_with("body"));

        // The witness: the scan that writes files takes the same save.
        let report = folder.scan().unwrap();
        assert!(report.flagged.is_empty(), "{report:?}");
        assert_eq!(read(dir.path(), "a.md"), None);
        assert_eq!(read(dir.path(), "moved.md"), Some(save));
    }

    #[test]
    fn a_save_is_held_while_the_moved_file_holds_an_edit_of_its_own() {
        for keeping in [false, true] {
            let (dir, folder, item_id) = moved_note_with_a_stale_save();
            let save = read(dir.path(), "a.md").unwrap();
            edit_unseen(&dir.path().join("moved.md"), "edit");
            let report = if keeping {
                folder.scan_keeping_files()
            } else {
                folder.scan()
            }
            .unwrap();
            let reason = "it is an old copy of moved.md, which holds an edit of its own; keep one of the two";
            assert_eq!(
                flagged_waiting(&report),
                [("a.md", "waiting")],
                "{keeping}: {report:?}"
            );
            assert_eq!(report.flagged[0].reason, reason, "{keeping}");
            assert_eq!(read(dir.path(), "a.md"), Some(save.clone()), "{keeping}");
            let conn = folder.core.conn().unwrap();
            let waits = state::stale_waits(&conn).unwrap();
            assert_eq!(waits.len(), 1, "{keeping}");
            assert_eq!(waits["a.md"].reason, reason);
            assert_eq!(waits["a.md"].hash, state::hash(save.as_bytes()));
            assert!(state::bound_at(&conn, "a.md").unwrap().is_none());
            drop(conn);
            // The moved file's own edit is not the save's to lose.
            assert!(
                read(dir.path(), "moved.md").unwrap().contains("edit"),
                "{keeping}"
            );
            // Either mode sends it: keeping files withholds only file writes.
            let kept = body_of(&folder, "moved.md");
            assert!(kept.starts_with("edit"), "{keeping}: {kept}");
            // Held until the save changes, though the edit has ended the
            // record of the move.
            assert!(
                !state::moved_from(&folder.core.conn().unwrap())
                    .unwrap()
                    .contains_key(&item_id),
                "{keeping}"
            );
            let again = folder.scan().unwrap();
            assert_eq!(flagged_waiting(&again), [("a.md", "waiting")], "{keeping}");
        }
    }

    fn body_on_disk(dir: &Path, name: &str) -> Option<String> {
        read(dir, name).map(|text| text.rsplit("---\n").next().unwrap_or_default().to_string())
    }

    #[test]
    fn a_file_held_beside_a_moved_file_in_another_case_stays_where_the_volume_keeps_case() {
        let (dir, folder) = settled_notes(&["q.md"]);
        if !keeps_apart(dir.path(), "q.probe", "Q.probe") {
            eprintln!("skipped: the temporary folder reads names in either case as one");
            return;
        }
        let item_id = bound_item(&folder, "q.md").unwrap();
        std::fs::write(dir.path().join("Q.md"), old_buffer(&item_id, "q", "copy")).unwrap();
        let report = folder.scan().unwrap();
        assert_eq!(flagged_waiting(&report), [("Q.md", "name")], "{report:?}");
        moved_by_a_pull(&dir, &folder, &item_id, "q.md", "q renamed.md");

        for _ in 0..2 {
            let report = folder.scan().unwrap();
            assert_eq!(report.deleted, 0, "{report:?}");
            assert_eq!(body_on_disk(dir.path(), "Q.md").as_deref(), Some("copy\n"));
            assert_eq!(
                body_on_disk(dir.path(), "q renamed.md").as_deref(),
                Some("body\n")
            );
            assert!(bound_paths(&folder).contains(&("q renamed.md".into(), item_id.clone())));
            assert!(body_of(&folder, "q renamed.md").starts_with("body"));
        }
    }

    #[test]
    fn a_new_file_at_the_old_case_of_a_renamed_file_leaves_both_where_the_volume_keeps_case() {
        let (dir, folder) = settled_notes(&["w.md"]);
        if !keeps_apart(dir.path(), "w.probe", "W.probe") {
            eprintln!("skipped: the temporary folder reads names in either case as one");
            return;
        }
        let item_id = bound_item(&folder, "w.md").unwrap();
        std::fs::rename(dir.path().join("w.md"), dir.path().join("W.md")).unwrap();
        folder.scan().unwrap();
        assert_eq!(bound_paths(&folder), [("W.md".into(), item_id.clone())]);
        // A record of a move from the old name, so only the hold keeps the
        // new file from being taken for an old buffer.
        state::set_moved_from(
            &folder.core.conn().unwrap(),
            &item_id,
            &state::MovedFrom {
                path: "w.md".into(),
                version: 5,
            },
        )
        .unwrap();
        std::fs::write(dir.path().join("w.md"), old_buffer(&item_id, "w", "neww")).unwrap();

        for _ in 0..2 {
            let report = folder.scan().unwrap();
            assert_eq!(flagged_waiting(&report), [("w.md", "name")], "{report:?}");
            assert_eq!(report.deleted, 0, "{report:?}");
            assert_eq!(body_on_disk(dir.path(), "w.md").as_deref(), Some("neww\n"));
            assert_eq!(body_on_disk(dir.path(), "W.md").as_deref(), Some("body\n"));
            assert_eq!(bound_paths(&folder), [("W.md".into(), item_id.clone())]);
        }
    }

    #[test]
    fn a_save_at_another_unicode_form_of_a_moved_name_stays_where_the_volume_keeps_forms_apart() {
        let (composed, decomposed) = ("caf\u{e9}.md", "cafe\u{301}.md");
        let (dir, folder, item_id) = moved_note_with_a_save(composed, decomposed);
        if !keeps_apart(dir.path(), "caf\u{e9}.probe", "cafe\u{301}.probe") {
            eprintln!("skipped: the temporary folder reads both Unicode forms as one name");
            return;
        }
        let report = folder.scan().unwrap();
        assert_eq!(report.deleted, 0, "{report:?}");
        assert_eq!(
            body_on_disk(dir.path(), decomposed).as_deref(),
            Some("stal\n")
        );
        assert_eq!(
            body_on_disk(dir.path(), "moved.md").as_deref(),
            Some("body\n")
        );
        assert!(bound_paths(&folder).contains(&("moved.md".into(), item_id)));
        assert!(body_of(&folder, "moved.md").starts_with("body"));
    }

    #[test]
    fn a_save_at_another_case_of_a_moved_name_is_taken_where_the_volume_folds_case() {
        let (dir, folder, item_id) = moved_note_with_a_save("a.md", "A.md");
        if keeps_apart(dir.path(), "a.probe", "A.probe") {
            eprintln!("skipped: the temporary folder keeps names in either case apart");
            return;
        }
        let report = folder.scan().unwrap();
        assert!(report.flagged.is_empty(), "{report:?}");
        assert_eq!(read(dir.path(), "a.md"), None);
        assert_eq!(
            body_on_disk(dir.path(), "moved.md").as_deref(),
            Some("stal\n")
        );
        assert_eq!(bound_paths(&folder), [("moved.md".into(), item_id)]);
        assert!(body_of(&folder, "moved.md").starts_with("stal"));
    }

    /// As if the copy had synced and the server had taken the folder's
    /// create of the file's item, so a pull reaches it, and the item's id.
    pub(super) fn landed(folder: &Folder, path: &str) -> String {
        use crate::store::{self, meta_set};
        let conn = folder.core.conn().unwrap();
        meta_set(&conn, store::META_EVENT_CURSOR, "10").unwrap();
        meta_set(&conn, crate::reach::FENCE, crate::scripted::FENCE).unwrap();
        meta_set(&conn, store::META_INSTANCE_ID, crate::scripted::INSTANCE).unwrap();
        meta_set(
            &conn,
            store::META_SLICE_TYPES,
            "[\"core.note\",\"core.file\"]",
        )
        .unwrap();
        meta_set(&conn, store::META_SLICE_TIER, "library").unwrap();
        let item_id = state::bound_at(&conn, path).unwrap().unwrap().item_id;
        conn.execute("UPDATE items SET version = 1 WHERE id = ?1", [&item_id])
            .unwrap();
        item_id
    }

    /// `settled_notes`, each note's create answered as a server would, so a
    /// watch's pass over them finds nothing to do.
    fn answered_notes(names: &[&str]) -> (ScannedDir, Folder) {
        answered_notes_in(serde_json::json!({ "query": {} }), names)
    }

    fn answered_notes_in(settings: Value, names: &[&str]) -> (ScannedDir, Folder) {
        let (dir, folder) = settled_notes_in(settings, names);
        for name in names {
            landed(&folder, name);
        }
        folder
            .core
            .conn()
            .unwrap()
            .execute("DELETE FROM queue", [])
            .unwrap();
        (dir, folder)
    }

    /// `answered_notes`, with a server that answers nothing it is not
    /// scripted to, and passes of a watch run over it until one renders
    /// nothing: the first renders each note, and the next takes in what the
    /// first wrote.
    pub(super) fn watched_notes(
        names: &[&str],
    ) -> (ScannedDir, Folder, crate::scripted::Scripted, watch::Passes) {
        watched_notes_in(serde_json::json!({ "query": {} }), names)
    }

    /// `watched_notes` over a folder with these settings.
    pub(super) fn watched_notes_in(
        settings: Value,
        names: &[&str],
    ) -> (ScannedDir, Folder, crate::scripted::Scripted, watch::Passes) {
        let (dir, folder) = answered_notes_in(settings, names);
        drop(folder);
        let server = crate::scripted::Scripted::start();
        let folder = Folder::open(
            dir.path(),
            Some(crate::Server {
                url: server.url(),
                key: "fixture".into(),
            }),
        )
        .unwrap();
        let mut passes = watch::Passes::default();
        rendered();
        passes.run(&folder, true).unwrap();
        assert!(rendered() > 0, "the first pass rendered no file");
        settle(&folder, &mut passes);
        (dir, folder, server, passes)
    }

    /// Runs quick passes until one renders nothing, which the third must.
    pub(super) fn settle(folder: &Folder, passes: &mut watch::Passes) {
        for _ in 0..3 {
            passes.run(folder, false).unwrap();
            if rendered() == 0 {
                return;
            }
        }
        panic!("three passes over an unchanged folder each rendered files");
    }

    fn files_of(dir: &Path) -> Vec<(String, String)> {
        let mut files: Vec<(String, String)> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_file())
            .map(|path| {
                (
                    path.file_name().unwrap().to_string_lossy().into_owned(),
                    std::fs::read_to_string(&path).unwrap(),
                )
            })
            .collect();
        files.sort();
        files
    }

    /// Changes the note's body in the copy, as a catch-up applying the
    /// server's change does.
    fn changed_on_the_server(folder: &Folder, path: &str, body: &str) {
        let conn = folder.core.conn().unwrap();
        let item_id = state::bound_at(&conn, path).unwrap().unwrap().item_id;
        let changed = conn
            .execute(
                "UPDATE items SET properties = json_set(properties, '$.body', ?2), version = version + 1 WHERE id = ?1",
                [item_id.as_str(), body],
            )
            .unwrap();
        assert_eq!(changed, 1);
    }

    #[test]
    fn a_quiet_watch_pass_renders_no_file_and_one_after_a_change_to_the_copy_does() {
        let (dir, folder, _server, mut passes) = watched_notes(&["a.md", "b.md"]);
        for (full, body) in [(false, "quick"), (true, "full")] {
            let files = files_of(dir.path());
            passes.run(&folder, full).unwrap();
            assert_eq!(rendered(), 0, "a quiet pass, full: {full}");
            assert_eq!(files_of(dir.path()), files);

            // The witness: the same pass over a copy the server changed
            // renders the files and writes the change.
            changed_on_the_server(&folder, "a.md", body);
            passes.run(&folder, full).unwrap();
            assert!(rendered() > 0, "full: {full}");
            let text = std::fs::read_to_string(dir.path().join("a.md")).unwrap();
            assert!(text.ends_with(body), "{text}");
            settle(&folder, &mut passes);
        }
    }

    fn settle_selecting(folder: &Folder, selection: &mut selective::Selection) {
        for _ in 0..8 {
            rendered_items();
            folder.pull_selecting(selection).unwrap();
            if rendered_items().is_empty() {
                return;
            }
        }
        panic!("selective pull did not settle");
    }

    fn assert_a_full_pull_changes_nothing(dir: &Path, folder: &Folder) {
        let before = files_of(dir);
        let full = folder.pull().unwrap();
        assert_eq!(full.written + full.rewritten + full.moved, 0, "{full:?}");
        assert_eq!(before, files_of(dir));
    }

    thread_local! {
        /// How many items this thread's pulls read from the copy.
        pub(super) static READ_ITEMS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// How many items this thread's pulls read since the last call.
    fn read_items() -> usize {
        READ_ITEMS.with(|read| read.replace(0))
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_pull_after_a_one_file_change_reads_only_what_the_change_reaches() {
        let paths: Vec<String> = (0..40).map(|n| format!("n{n:02}.md")).collect();
        let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
        let (dir, folder, _server, _) = watched_notes(&paths);
        referenced_on_the_server(&folder, "edge-0-1", "n00.md", "n01.md");
        changed_on_the_server(&folder, "n00.md", "[[n01.md]]");
        let linking = id_at(&folder, "n00.md");
        let mut selection = selective::Selection::default();
        settle_selecting(&folder, &mut selection);
        // The witness: a pull of every item reads the whole copy.
        read_items();
        folder.pull().unwrap();
        assert!(read_items() >= paths.len());
        let text = |path: &str| std::fs::read_to_string(dir.path().join(path)).unwrap_or_default();
        for case in [
            "edit",
            "server change",
            "rename",
            "delete",
            "relink after a retitle",
            "copy changed",
        ] {
            match case {
                "edit" => {
                    std::fs::write(dir.path().join("n05.md"), text("n05.md") + "\nedited\n")
                        .unwrap();
                    folder.scan().unwrap();
                }
                "server change" => changed_on_the_server(&folder, "n06.md", "from the server"),
                "rename" => {
                    std::fs::rename(dir.path().join("n07.md"), dir.path().join("seventh.md"))
                        .unwrap();
                    folder.scan().unwrap();
                }
                "delete" => {
                    let id = id_at(&folder, "n08.md");
                    folder.core.conn().unwrap().execute(
                        "UPDATE items SET state = 'trashed', version = version + 1 WHERE id = ?1",
                        [&id],
                    ).unwrap();
                }
                "relink after a retitle" => {
                    renamed_on_the_server(&folder, "n01.md", "bee", "bee.md");
                }
                "copy changed" => {
                    // Another item answering to the name the link uses reaches
                    // the linking file through the names alone, which the
                    // failed attempts brought up to date.
                    let id = id_at(&folder, "n09.md");
                    folder.core.conn().unwrap().execute(
                        "UPDATE items SET properties = json_set(properties, '$.title', 'bee'), version = version + 1 WHERE id = ?1",
                        [&id],
                    ).unwrap();
                    let failing = crate::fault::fail_on_this_thread("folder-pull-copy-changes");
                    let error = folder.pull_selecting(&mut selection).unwrap_err();
                    assert!(copy_changed(&error), "{error}");
                    drop(failing);
                }
                _ => unreachable!(),
            }
            read_items();
            rendered_items();
            folder.pull_selecting(&mut selection).unwrap();
            let read = read_items();
            assert!(
                read > 0 && read < paths.len() / 4,
                "{case}: read {read} items"
            );
            let rendered = rendered_items();
            assert!(rendered.len() < paths.len() / 4, "{case}: {rendered:?}");
            match case {
                "edit" => assert!(text("n05.md").ends_with("\nedited\n"), "{}", text("n05.md")),
                "server change" => assert!(text("n06.md").ends_with("from the server")),
                "rename" => {
                    assert!(!dir.path().join("n07.md").exists());
                    assert!(!text("seventh.md").is_empty());
                }
                "delete" => assert!(!dir.path().join("n08.md").exists()),
                "relink after a retitle" => {
                    assert!(text("n00.md").contains("[[bee]]"), "{}", text("n00.md"));
                }
                "copy changed" => assert!(rendered.contains(&linking), "{rendered:?}"),
                _ => unreachable!(),
            }
            settle_selecting(&folder, &mut selection);
            assert_a_full_pull_changes_nothing(dir.path(), &folder);
        }
    }

    /// The ends the folder holds a pin of, sorted.
    fn held_ends(folder: &Folder) -> Vec<String> {
        let mut ends: Vec<String> = state::edge_ends(&folder.core.conn().unwrap())
            .unwrap()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        ends.sort();
        ends
    }

    #[test]
    fn a_narrow_pull_keeps_the_pins_of_the_ends_of_files_it_did_not_read() {
        const X: &str = "01a00000-0000-7000-8000-0000000000a1";
        const Y: &str = "01a00000-0000-7000-8000-0000000000a2";
        let (_dir, folder, _server, mut passes) = watched_notes_in(
            serde_json::json!({ "query": { "types": ["core.note"] } }),
            &["a.md", "b.md"],
        );
        // Tasks outside the folder's query, each the end of one note's line.
        {
            let conn = folder.core.conn().unwrap();
            for (id, edge, note) in [(X, "about-x", "a.md"), (Y, "about-y", "b.md")] {
                crate::store::put_server_item(
                    &conn,
                    &crate::store::testing::wire_item(
                        id,
                        "core.task",
                        "active",
                        "2026-01-01T00:00:00Z",
                        serde_json::json!({ "title": id }),
                    ),
                    None,
                    &marfa_rules::catalog::Catalog::empty(),
                )
                .unwrap();
                let source = state::bound_at(&conn, note).unwrap().unwrap().item_id;
                crate::store::put_server_edge(
                    &conn,
                    &crate::store::testing::wire_edge(edge, &source, id, "about"),
                )
                .unwrap();
            }
        }
        settle(&folder, &mut passes);
        assert_eq!(
            held_ends(&folder),
            [X, Y],
            "the witness: both ends are held"
        );

        changed_on_the_server(&folder, "a.md", "from the server");
        // A pass the server's follow wakes.
        passes.run(&folder, false).unwrap();
        assert_eq!(held_ends(&folder), [X, Y], "the pass that took the change");
        read_items();
        let mut late = 0;
        for tick in 0..9 {
            passes.tick(&folder).unwrap();
            assert_eq!(held_ends(&folder), [X, Y], "tick {tick}");
            let read = read_items();
            if tick >= 3 {
                late += read;
            }
        }
        assert_eq!(late, 0, "the watch is still reading items after it settled");
    }

    #[test]
    fn a_title_another_item_takes_reaches_the_file_of_an_edge_not_its_own() {
        let (dir, folder, _server, _) = watched_notes(&["a.md", "b.md", "c.md"]);
        referenced_on_the_server(&folder, "edge-a-b", "a.md", "b.md");
        let a = id_at(&folder, "a.md");
        let c = id_at(&folder, "c.md");
        let mut selection = selective::Selection::default();
        settle_selecting(&folder, &mut selection);
        for title in ["b.md", "different"] {
            folder.core.conn().unwrap().execute(
                "UPDATE items SET properties = json_set(properties, '$.title', ?2), version = version + 1 WHERE id = ?1",
                [&c, title],
            ).unwrap();
            rendered_items();
            folder.pull_selecting(&mut selection).unwrap();
            assert!(
                rendered_items().contains(&a),
                "a not reached by collision {title}"
            );
            settle_selecting(&folder, &mut selection);
            assert_a_full_pull_changes_nothing(dir.path(), &folder);
        }
    }

    #[test]
    fn a_title_another_item_takes_reaches_the_file_when_the_narrow_pull_falls_back() {
        let (dir, folder, _server, _) = watched_notes(&["a.md", "b.md", "c.md"]);
        referenced_on_the_server(&folder, "edge-a-b", "a.md", "b.md");
        let a = id_at(&folder, "a.md");
        let c = id_at(&folder, "c.md");
        let mut selection = selective::Selection::default();
        settle_selecting(&folder, &mut selection);
        for title in ["b.md", "different"] {
            folder.core.conn().unwrap().execute(
                "UPDATE items SET properties = json_set(properties, '$.title', ?2), version = version + 1 WHERE id = ?1",
                [&c, title],
            ).unwrap();
            // The read set passes the limit, so the full pull runs in its
            // place, with the names the narrow pull brought up to date.
            selective::ATTACHED_LIMIT.with(|limit| limit.set(0));
            rendered_items();
            folder.pull_selecting(&mut selection).unwrap();
            selective::ATTACHED_LIMIT.with(|limit| limit.set(selective::MOST_ATTACHED));
            assert!(
                rendered_items().contains(&a),
                "a not reached by collision {title}"
            );
            settle_selecting(&folder, &mut selection);
            assert_a_full_pull_changes_nothing(dir.path(), &folder);
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_narrow_pull_sends_a_refused_placement_once_the_key_is_granted_again() {
        let key = |grant: &str| {
            crate::scripted::json(
                200,
                &format!(r#"{{"id":"key","edge_permissions":{{"{grant}":"write"}}}}"#),
            )
        };
        let paths: Vec<String> = (0..12).map(|n| format!("n{n:02}.md")).collect();
        let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
        let (_dir, folder, server, _) = watched_notes(&paths);
        server.on("/keys/current", vec![key("references")]);
        let id = id_at(&folder, "n00.md");
        let mut selection = selective::Selection::default();
        settle_selecting(&folder, &mut selection);

        // The server refused the placement, which the copy took back, and the
        // key's grant has not changed since.
        folder.withhold(&id, "n00.md").unwrap();
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                "DELETE FROM edges WHERE from_id = ?1 AND edge_type = ?2",
                [&id, PLACEMENT_EDGE],
            )
            .unwrap();
        settle_selecting(&folder, &mut selection);
        assert!(
            folder.placement(&id).unwrap().is_none(),
            "a placement was sent under the refusal that withholds it"
        );

        server.on("/keys/current", vec![key("*")]);
        *folder.key.lock().unwrap() = None;
        read_items();
        folder.pull_selecting(&mut selection).unwrap();
        assert!(
            read_items() < paths.len(),
            "the witness for a narrow pull: it read every item"
        );
        assert!(
            folder.placement(&id).unwrap().is_some(),
            "a narrow pull left a refused placement unsent after the key's grant was restored"
        );
    }

    #[test]
    fn a_narrow_pull_shows_the_title_of_an_end_it_pinned() {
        const X: &str = "01a00000-0000-7000-8000-0000000000b1";
        let (dir, folder, server, _) = watched_notes_in(
            serde_json::json!({ "query": { "types": ["core.note"] } }),
            &["a.md"],
        );
        // A task the copy does not hold, which a pin reads from the server.
        server.on(
            "/items/bulk-get",
            vec![crate::scripted::certified(crate::scripted::json(
                200,
                &serde_json::json!({
                    "listed": [true],
                    "data": [{
                        "id": X, "type": "core.task", "state": "active",
                        "properties": { "title": "xylophone" },
                        "version": 1, "schema_version": 1, "source": "test",
                        "occurred_at": "2026-01-01T00:00:00Z",
                        "created_at": "2026-01-01T00:00:00Z",
                        "updated_at": "2026-01-01T00:00:00Z"
                    }],
                    "metadata": [{ "item_id": X, "tags": [] }]
                })
                .to_string(),
            ))],
        );
        let mut selection = selective::Selection::default();
        settle_selecting(&folder, &mut selection);
        assert!(
            folder.core.get(X).unwrap().is_none(),
            "the witness: X is not held"
        );

        let a = id_at(&folder, "a.md");
        crate::store::put_server_edge(
            &folder.core.conn().unwrap(),
            &crate::store::testing::wire_edge("about-x", &a, X, "about"),
        )
        .unwrap();
        changed_on_the_server(&folder, "a.md", "from the server");
        folder.pull_selecting(&mut selection).unwrap();
        assert!(folder.core.get(X).unwrap().is_some(), "X was not pinned");
        let text = std::fs::read_to_string(dir.path().join("a.md")).unwrap();
        assert!(text.contains("xylophone"), "{text}");
        assert!(!text.contains(X), "{text}");
        settle_selecting(&folder, &mut selection);
        assert_a_full_pull_changes_nothing(dir.path(), &folder);
    }

    #[test]
    fn a_name_a_pinned_end_takes_reaches_the_files_that_name_it_on_the_next_pull() {
        const X: &str = "01a00000-0000-7000-8000-0000000000b2";
        let (dir, folder, server, _) = watched_notes_in(
            serde_json::json!({ "query": { "types": ["core.note"] } }),
            &["a.md", "b.md", "c.md"],
        );
        // A task titled as a note's file is, which a pin reads from the
        // server.
        server.on(
            "/items/bulk-get",
            vec![crate::scripted::certified(crate::scripted::json(
                200,
                &serde_json::json!({
                    "listed": [true],
                    "data": [{
                        "id": X, "type": "core.task", "state": "active",
                        "properties": { "title": "b.md" },
                        "version": 1, "schema_version": 1, "source": "test",
                        "occurred_at": "2026-01-01T00:00:00Z",
                        "created_at": "2026-01-01T00:00:00Z",
                        "updated_at": "2026-01-01T00:00:00Z"
                    }],
                    "metadata": [{ "item_id": X, "tags": [] }]
                })
                .to_string(),
            ))],
        );
        referenced_on_the_server(&folder, "edge-c-b", "c.md", "b.md");
        let mut selection = selective::Selection::default();
        settle_selecting(&folder, &mut selection);
        assert!(
            folder.core.get(X).unwrap().is_none(),
            "the witness: X is not held"
        );

        let a = id_at(&folder, "a.md");
        let c = id_at(&folder, "c.md");
        crate::store::put_server_edge(
            &folder.core.conn().unwrap(),
            &crate::store::testing::wire_edge("about-x", &a, X, "about"),
        )
        .unwrap();
        changed_on_the_server(&folder, "a.md", "from the server");
        rendered_items();
        folder.pull_selecting(&mut selection).unwrap();
        assert!(folder.core.get(X).unwrap().is_some(), "X was not pinned");
        assert!(
            !rendered_items().contains(&c),
            "the witness: the pull that pins X does not render c.md"
        );

        folder.pull_selecting(&mut selection).unwrap();
        assert!(
            rendered_items().contains(&c),
            "c.md was not rendered once b.md's name belonged to two items"
        );
        settle_selecting(&folder, &mut selection);
        assert_a_full_pull_changes_nothing(dir.path(), &folder);
    }

    #[test]
    fn a_body_link_that_hides_an_edge_follows_the_retitle_of_its_target() {
        let (dir, folder, _server, _) = watched_notes(&["a.md", "b.md", "c.md"]);
        referenced_on_the_server(&folder, "edge-a-b", "a.md", "b.md");
        changed_on_the_server(&folder, "a.md", "[[b.md]]");
        let mut selection = selective::Selection::default();
        settle_selecting(&folder, &mut selection);
        assert!(
            !std::fs::read_to_string(dir.path().join("a.md"))
                .unwrap()
                .contains("references:")
        );
        renamed_on_the_server(&folder, "b.md", "bee", "bee.md");
        settle_selecting(&folder, &mut selection);
        // The link names the item by its new title (`folder-documents/body-link-retitled`),
        // so it still carries the edge.
        let text = std::fs::read_to_string(dir.path().join("a.md")).unwrap();
        assert!(text.contains("[[bee]]"), "{text}");
        assert!(!text.contains("references:"), "{text}");
        assert_a_full_pull_changes_nothing(dir.path(), &folder);
    }

    #[test]
    fn a_rename_on_disk_reaches_the_file_that_shows_the_path() {
        let (dir, folder, _server, _) = watched_notes(&["a.md", "b.md", "c.md"]);
        referenced_on_the_server(&folder, "edge-a-b", "a.md", "b.md");
        let a = id_at(&folder, "a.md");
        let mut selection = selective::Selection::default();
        settle_selecting(&folder, &mut selection);
        std::fs::rename(dir.path().join("b.md"), dir.path().join("renamed.md")).unwrap();
        folder.scan().unwrap();
        rendered_items();
        folder.pull_selecting(&mut selection).unwrap();
        assert!(rendered_items().contains(&a));
        settle_selecting(&folder, &mut selection);
        assert_a_full_pull_changes_nothing(dir.path(), &folder);
    }

    #[test]
    fn a_change_to_the_types_the_generation_or_the_settings_renders_every_file() {
        let (dir, folder, _server, _) = watched_notes(&["a.md", "b.md", "c.md"]);
        let all: std::collections::BTreeSet<_> =
            ["a.md", "b.md", "c.md"].map(|p| id_at(&folder, p)).into();
        let mut selection = selective::Selection::default();
        settle_selecting(&folder, &mut selection);
        for kind in [
            "types",
            "edge_types",
            "declared_types",
            "generation",
            "settings",
        ] {
            {
                let conn = folder.core.conn().unwrap();
                match kind {
                    "declared_types" => {
                        conn.execute("INSERT INTO declared_types (id, json) SELECT id, json FROM types LIMIT 1", []).unwrap();
                    }
                    "types" | "edge_types" => {
                        let count = conn
                            .execute(&format!("UPDATE {kind} SET id = id"), [])
                            .unwrap();
                        assert!(count > 0, "empty {kind}");
                    }
                    "generation" => crate::reach::advance_generation(&conn).unwrap(),
                    "settings" => {
                        conn.execute("UPDATE items SET properties = json_set(properties, '$.title', 'changed folder') WHERE id = ?1", [&folder.folder]).unwrap();
                    }
                    _ => unreachable!(),
                }
            }
            rendered_items();
            folder.pull_selecting(&mut selection).unwrap();
            assert_eq!(rendered_items(), all, "{kind}");
            settle_selecting(&folder, &mut selection);
            assert_a_full_pull_changes_nothing(dir.path(), &folder);
        }
    }

    #[test]
    fn a_change_made_after_the_choice_is_rendered_by_the_next_pull() {
        let (dir, folder, _server, _) = watched_notes(&["a.md", "b.md"]);
        let mut selection = selective::Selection::default();
        settle_selecting(&folder, &mut selection);
        let settings = folder.settings().unwrap();
        let catalog = crate::catalog::load(&folder.core.conn().unwrap()).unwrap();
        let names = Names::load(&folder.core.conn().unwrap(), &catalog, &BoundFiles).unwrap();
        let mut pick = selection.begin(&folder).unwrap();
        selection
            .choose(&folder, &mut pick, &settings, &names)
            .unwrap();
        for p in ["a.md", "b.md"] {
            pick.settle(&id_at(&folder, p));
        }
        changed_on_the_server(&folder, "a.md", "arrived during pull");
        let members = folder.members(&settings).unwrap();
        selection.end(pick, &settings, names, members, HashSet::new());
        folder.pull_selecting(&mut selection).unwrap();
        assert!(
            std::fs::read_to_string(dir.path().join("a.md"))
                .unwrap()
                .ends_with("arrived during pull")
        );
        settle_selecting(&folder, &mut selection);
        assert_a_full_pull_changes_nothing(dir.path(), &folder);
    }

    #[test]
    fn an_attachments_names_and_kind_reach_the_file_that_embeds_it() {
        let (dir, folder, _server, _) = watched_notes(&["a.md", "c.md"]);
        std::fs::write(dir.path().join("photo.bin"), "binary fixture").unwrap();
        folder.scan().unwrap();
        let file = landed(&folder, "photo.bin");
        let a = id_at(&folder, "a.md");
        folder
            .core
            .conn()
            .unwrap()
            .execute("DELETE FROM queue", [])
            .unwrap();
        let edge = crate::store::testing::wire_edge("attachment", &file, &a, ATTACHMENT_EDGE);
        crate::store::put_server_edge(&folder.core.conn().unwrap(), &edge).unwrap();
        changed_on_the_server(&folder, "a.md", "![[photo.bin]]");
        let mut selection = selective::Selection::default();
        settle_selecting(&folder, &mut selection);
        for change in ["title-and-path", "kind"] {
            match change {
                "title-and-path" => {
                    renamed_on_the_server(&folder, "photo.bin", "image.bin", "image.bin")
                }
                _ => {
                    folder.core.conn().unwrap().execute("UPDATE items SET type = 'core.note', version = version + 1 WHERE id = ?1", [&file]).unwrap();
                }
            }
            rendered_items();
            folder.pull_selecting(&mut selection).unwrap();
            assert!(
                rendered_items().contains(&a),
                "host not reached after {change}"
            );
            settle_selecting(&folder, &mut selection);
            assert_a_full_pull_changes_nothing(dir.path(), &folder);
        }
    }

    #[test]
    fn a_change_to_what_the_filter_or_beneath_takes_in_renders_as_a_full_pull_does() {
        let (dir, folder, _server, _) = watched_notes(&["a.md", "b.md", "c.md", "d.md"]);
        let ids = ["a.md", "b.md", "c.md", "d.md"].map(|p| id_at(&folder, p));
        for (n, (from, to)) in [(0, 1), (1, 2), (2, 3)].into_iter().enumerate() {
            let edge = crate::store::testing::wire_edge(
                &format!("parent-{n}"),
                &ids[from],
                &ids[to],
                "parent-of",
            );
            crate::store::put_server_edge(&folder.core.conn().unwrap(), &edge).unwrap();
        }
        folder.core.conn().unwrap().execute("UPDATE items SET properties = json_set(properties, '$.query.beneath', ?2) WHERE id = ?1", [&folder.folder, &ids[0]]).unwrap();
        let mut selection = selective::Selection::default();
        settle_selecting(&folder, &mut selection);
        assert!(
            folder
                .members(&folder.settings().unwrap())
                .unwrap()
                .contains(&ids[3])
        );
        folder
            .core
            .conn()
            .unwrap()
            .execute("DELETE FROM edges WHERE id = 'parent-0'", [])
            .unwrap();
        assert!(
            !folder
                .members(&folder.settings().unwrap())
                .unwrap()
                .contains(&ids[3])
        );
        settle_selecting(&folder, &mut selection);
        assert_a_full_pull_changes_nothing(dir.path(), &folder);
        folder.core.conn().unwrap().execute("UPDATE items SET properties = json_set(json_remove(properties, '$.query.beneath'), '$.query.filter', 'properties.title eq \"c.md\"') WHERE id = ?1", [&folder.folder]).unwrap();
        settle_selecting(&folder, &mut selection);
        let c = &ids[2];
        folder.core.conn().unwrap().execute("UPDATE items SET properties = json_set(properties, '$.title', 'different') WHERE id = ?1", [c]).unwrap();
        assert!(
            !folder
                .members(&folder.settings().unwrap())
                .unwrap()
                .contains(c)
        );
        settle_selecting(&folder, &mut selection);
        assert_a_full_pull_changes_nothing(dir.path(), &folder);
    }

    #[test]
    fn a_path_whose_file_has_an_item_holds_that_item_and_what_is_beneath_it() {
        let (_dir, folder, _server, _) = watched_notes(&["umbrella.md", "project.md", "child.md"]);
        let [umbrella, project, child] =
            ["umbrella.md", "project.md", "child.md"].map(|p| id_at(&folder, p));
        for (n, (from, to)) in [(&umbrella, &project), (&project, &child)]
            .into_iter()
            .enumerate()
        {
            let edge =
                crate::store::testing::wire_edge(&format!("parent-{n}"), from, to, "parent-of");
            crate::store::put_server_edge(&folder.core.conn().unwrap(), &edge).unwrap();
        }
        let members = |beneath: &str| {
            folder.core.conn().unwrap().execute("UPDATE items SET properties = json_set(properties, '$.query.beneath', ?2) WHERE id = ?1", [&folder.folder, beneath]).unwrap();
            let settings = folder.settings().unwrap();
            assert!(settings.pending_beneath().is_some());
            folder.members(&settings).unwrap()
        };
        assert_eq!(
            members("project.md"),
            HashSet::from([project.clone(), child.clone()])
        );
        assert!(members("missing.md").is_empty());
    }

    #[test]
    fn an_edit_on_disk_then_withdrawn_renders_as_a_full_pull_does() {
        let (dir, folder, _server, _) = watched_notes(&["a.md", "b.md"]);
        let a = id_at(&folder, "a.md");
        let mut selection = selective::Selection::default();
        settle_selecting(&folder, &mut selection);
        let path = dir.path().join("a.md");
        let text = std::fs::read_to_string(&path)
            .unwrap()
            .replace("body", "edited body");
        std::fs::write(&path, text).unwrap();
        folder.scan().unwrap();
        settle_selecting(&folder, &mut selection);
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("edited body")
        );
        let queued = folder.core.queue().unwrap();
        assert!(!queued.is_empty());
        for write in queued {
            let conn = folder.core.conn().unwrap();
            let held = crate::store::held_for(&conn, &write.id).unwrap();
            crate::store::withdraw(&conn, &write, &held).unwrap();
        }
        settle_selecting(&folder, &mut selection);
        assert!(
            !folder.core.get(&a).unwrap().unwrap().properties["body"]
                .as_str()
                .unwrap()
                .contains("edited body")
        );
        assert_a_full_pull_changes_nothing(dir.path(), &folder);
    }

    #[test]
    fn an_edge_outside_the_folder_with_unreadable_properties_does_not_stop_the_watch() {
        let (_dir, folder, _server, mut passes) = watched_notes(&["a.md", "b.md"]);
        let edge =
            crate::store::testing::wire_edge("outside-edge", "outside-a", "outside-b", LINK_EDGE);
        {
            let conn = folder.core.conn().unwrap();
            crate::store::put_server_edge(&conn, &edge).unwrap();
            conn.execute(
                "UPDATE edges SET properties = 'not-json' WHERE id = 'outside-edge'",
                [],
            )
            .unwrap();
        }
        folder.pull().unwrap();
        passes.run(&folder, false).unwrap();
    }

    pub(super) fn id_at(folder: &Folder, path: &str) -> String {
        state::bound_at(&folder.core.conn().unwrap(), path)
            .unwrap()
            .unwrap()
            .item_id
    }

    /// A `references` edge from the item at `from` to the item at `to`, as a
    /// catch-up takes one in.
    fn referenced_on_the_server(folder: &Folder, id: &str, from: &str, to: &str) {
        let edge = crate::store::testing::wire_edge(
            id,
            &id_at(folder, from),
            &id_at(folder, to),
            LINK_EDGE,
        );
        crate::store::put_server_edge(&folder.core.conn().unwrap(), &edge).unwrap();
    }

    /// Retitles the item at `path` and moves its file to `to`, as a catch-up
    /// taking in the server's change to both does.
    fn renamed_on_the_server(folder: &Folder, path: &str, title: &str, to: &str) {
        let id = id_at(folder, path);
        let place = folder
            .core
            .edges_from(&id)
            .unwrap()
            .into_iter()
            .find(|edge| edge.edge_type == PLACEMENT_EDGE && edge.to_id == folder.folder)
            .unwrap();
        let mut edge = place.as_wire();
        edge.properties.insert("path".into(), serde_json::json!(to));
        edge.version += 1;
        let conn = folder.core.conn().unwrap();
        let changed = conn
            .execute(
                "UPDATE items SET properties = json_set(properties, '$.title', ?2), version = version + 1 WHERE id = ?1",
                [id.as_str(), title],
            )
            .unwrap();
        assert_eq!(changed, 1);
        crate::store::put_server_edge(&conn, &edge).unwrap();
    }

    /// A note titled `title` the server places at `path`.
    fn titled_remotely(folder: &Folder, id: &str, title: &str, path: &str) {
        let conn = folder.core.conn().unwrap();
        crate::store::upsert_item(
            &conn,
            &crate::store::testing::note(id, title, "body", "2026-01-01T00:00:00Z"),
            None,
            &Default::default(),
        )
        .unwrap();
        let mut edge = crate::store::testing::wire_edge(
            &format!("{id}-place"),
            id,
            &folder.folder,
            PLACEMENT_EDGE,
        );
        edge.properties
            .insert("path".into(), serde_json::json!(path));
        crate::store::put_server_edge(&conn, &edge).unwrap();
    }

    /// Runs quick passes until one renders nothing, answering the items the
    /// others rendered. A file's move can come after another file showing
    /// its item rendered, which the next pass renders again.
    fn quieted(folder: &Folder, passes: &mut watch::Passes) -> std::collections::BTreeSet<String> {
        rendered_items();
        let mut items = std::collections::BTreeSet::new();
        for _ in 0..5 {
            passes.run(folder, false).unwrap();
            let pass = rendered_items();
            if pass.is_empty() {
                return items;
            }
            items.extend(pass);
        }
        panic!("five passes over a folder after one change each rendered files");
    }

    /// Makes a series of changes to a watched folder's copy, each
    /// followed by quick passes until one renders nothing, and after each
    /// pulls once as a one-off pull does, rendering every file. Answers the
    /// first change after which that pull wrote a file, where the watch's
    /// choice of the files to render left out one a change reached.
    fn first_missed(neighbors_left_out: bool) -> Option<&'static str> {
        let (dir, folder, _server, mut passes) = watched_notes(&["a.md", "b.md", "c.md", "d.md"]);
        selective::LEAVE_OUT_NEIGHBORS.with(|left_out| left_out.set(neighbors_left_out));
        let steps: [(&str, &dyn Fn()); 5] = [
            ("an edge from a to b", &|| {
                referenced_on_the_server(&folder, "edge-a-b", "a.md", "b.md");
            }),
            ("b renamed", &|| {
                renamed_on_the_server(&folder, "b.md", "bee", "b2.md")
            }),
            ("another item takes b's title", &|| {
                titled_remotely(
                    &folder,
                    "01a00000-0000-7000-8000-0000000000e1",
                    "bee",
                    "z.md",
                );
            }),
            ("an edge from c to d", &|| {
                referenced_on_the_server(&folder, "edge-c-d", "c.md", "d.md");
            }),
            ("c's body changed", &|| {
                changed_on_the_server(&folder, "c.md", "changed")
            }),
        ];
        let mut missed = None;
        for (step, change) in steps {
            change();
            quieted(&folder, &mut passes);
            let files = files_of(dir.path());
            let full = folder.pull().unwrap();
            if full.written + full.rewritten + full.moved > 0 || files_of(dir.path()) != files {
                missed = Some(step);
                break;
            }
            settle(&folder, &mut passes);
        }
        selective::LEAVE_OUT_NEIGHBORS.with(|left_out| left_out.set(false));
        missed
    }

    #[test]
    fn a_watch_pull_renders_every_file_a_change_reaches_as_a_full_pull_would() {
        assert_eq!(first_missed(false), None);
    }

    /// The witness: a choice that leaves out the files showing a changed
    /// item is caught.
    #[test]
    fn a_watch_pull_that_leaves_out_a_file_a_change_reaches_is_caught() {
        assert_eq!(first_missed(true), Some("b renamed"));
    }

    #[test]
    fn a_watch_pull_renders_only_the_file_a_change_reaches_and_those_showing_its_item() {
        let (dir, folder, _server, mut passes) = watched_notes(&["a.md", "b.md", "c.md"]);
        let (a, b, c) = (
            id_at(&folder, "a.md"),
            id_at(&folder, "b.md"),
            id_at(&folder, "c.md"),
        );
        referenced_on_the_server(&folder, "edge-a-b", "a.md", "b.md");
        passes.run(&folder, false).unwrap();
        let text = std::fs::read_to_string(dir.path().join("a.md")).unwrap();
        assert!(text.contains("[[b.md]]"), "{text}");
        settle(&folder, &mut passes);

        // The witness: the first pull of a watch renders every file.
        let mut fresh = watch::Passes::default();
        fresh.run(&folder, false).unwrap();
        assert_eq!(
            rendered_items(),
            [&a, &b, &c].into_iter().cloned().collect()
        );
        settle(&folder, &mut fresh);

        renamed_on_the_server(&folder, "b.md", "bee", "b2.md");
        assert_eq!(
            quieted(&folder, &mut fresh),
            [&a, &b].into_iter().cloned().collect()
        );
        let text = std::fs::read_to_string(dir.path().join("a.md")).unwrap();
        assert!(text.contains("[[bee]]"), "{text}");
        assert!(dir.path().join("b2.md").exists());
    }

    #[cfg(debug_assertions)]
    #[test]
    fn the_hourly_full_render_tells_of_each_file_the_choice_left_out() {
        let (dir, folder, _server, mut passes) = watched_notes(&["a.md", "b.md"]);
        let narrow = crate::fault::fail_on_this_thread("folder-selection-narrow");
        changed_on_the_server(&folder, "a.md", "missed");
        passes.run(&folder, false).unwrap();
        drop(narrow);
        let text = std::fs::read_to_string(dir.path().join("a.md")).unwrap();
        assert!(!text.ends_with("missed"), "{text}");

        // Within the hour, a full pass of the quiet folder renders nothing.
        passes.run(&folder, true).unwrap();
        assert_eq!(rendered(), 0);
        assert_eq!(passes.missed, Vec::<String>::new());

        passes.render_all_next();
        passes.run(&folder, false).unwrap();
        assert_eq!(
            rendered_items(),
            [id_at(&folder, "a.md"), id_at(&folder, "b.md")].into()
        );
        let text = std::fs::read_to_string(dir.path().join("a.md")).unwrap();
        assert!(text.ends_with("missed"), "{text}");
        assert_eq!(passes.missed, ["a.md"]);
    }

    /// An item the server places at `path`, which the folder has no file of.
    fn placed_remotely(folder: &Folder, path: &str) -> String {
        let id = "01a00000-0000-7000-8000-0000000000f9";
        let conn = folder.core.conn().unwrap();
        crate::store::upsert_item(
            &conn,
            &crate::store::testing::note(id, "remote", "body", "2026-01-01T00:00:00Z"),
            None,
            &Default::default(),
        )
        .unwrap();
        let mut edge =
            crate::store::testing::wire_edge("remote-place", id, &folder.folder, PLACEMENT_EDGE);
        edge.properties
            .insert("path".into(), serde_json::json!(path));
        crate::store::put_server_edge(&conn, &edge).unwrap();
        id.to_string()
    }

    /// Makes `dir` another folder, which this folder does not write into.
    fn nested_folder(dir: &Path) -> PathBuf {
        let state = dir.join(STATE_DIR);
        std::fs::create_dir_all(&state).unwrap();
        let store = state.join("core.sqlite");
        std::fs::write(&store, "").unwrap();
        store
    }

    /// Runs a quick and two full passes, as a watch would after a change.
    fn quick_then_full(folder: &Folder, passes: &mut watch::Passes) {
        for full in [false, true, true] {
            passes.run(folder, full).unwrap();
        }
    }

    #[test]
    fn a_watch_pass_writes_a_file_once_the_folder_around_its_path_is_gone() {
        let (dir, folder, _server, mut passes) = watched_notes(&["a.md"]);
        let boundary = nested_folder(&dir.path().join("nested"));
        placed_remotely(&folder, "nested/remote.md");
        quick_then_full(&folder, &mut passes);
        let file = dir.path().join("nested/remote.md");
        assert!(!file.exists());
        // A pull that leaves an item outside the folder is still reused.
        settle(&folder, &mut passes);
        passes.run(&folder, true).unwrap();
        assert_eq!(rendered(), 0, "a quiet full pass rendered a file");

        std::fs::remove_file(&boundary).unwrap();
        passes.run(&folder, false).unwrap();
        assert!(file.exists(), "the next pass left the file unwritten");
    }

    #[cfg(unix)]
    #[test]
    fn a_watch_pass_writes_a_file_once_a_link_in_its_path_is_gone() {
        let (dir, folder, _server, mut passes) = watched_notes(&["a.md"]);
        let away = tempfile::tempdir().unwrap();
        let link = dir.path().join("linked");
        std::os::unix::fs::symlink(away.path(), &link).unwrap();
        placed_remotely(&folder, "linked/remote.md");
        quick_then_full(&folder, &mut passes);
        let file = dir.path().join("linked/remote.md");
        assert!(!away.path().join("remote.md").exists());
        settle(&folder, &mut passes);

        std::fs::remove_file(&link).unwrap();
        passes.run(&folder, false).unwrap();
        assert!(file.exists(), "the next pass left the file unwritten");
        assert!(!away.path().join("remote.md").exists());
    }

    #[test]
    fn a_watch_pass_takes_a_departed_file_away_once_the_folder_around_it_is_gone() {
        let (dir, folder, _server, mut passes) = watched_notes(&["a.md"]);
        let boundary = nested_folder(&dir.path().join("nested"));
        let file = dir.path().join("nested/old.md");
        let bytes = b"---\ntitle: old\n---\nold\n";
        std::fs::write(&file, bytes).unwrap();
        {
            let conn = folder.core.conn().unwrap();
            let id = "01a00000-0000-7000-8000-0000000000f8";
            crate::store::upsert_item(
                &conn,
                &crate::store::testing::wire_item(
                    id,
                    "core.note",
                    "trashed",
                    "2026-01-01T00:00:00Z",
                    serde_json::json!({ "title": "old", "body": "old" }),
                ),
                None,
                &Default::default(),
            )
            .unwrap();
            state::bind(
                &conn,
                &state::Bound {
                    path: "nested/old.md".into(),
                    item_id: id.into(),
                    identity: None,
                    content_hash: state::hash(bytes),
                    presentation: None,
                    blob: None,
                    written_hash: Some(state::hash(bytes)),
                    links: Vec::new(),
                    embeds: Vec::new(),
                    lines: Vec::new(),
                    edit_line: None,
                    held: None,
                    own: None,
                    writes: state::Writes::default(),
                },
            )
            .unwrap();
        }
        quick_then_full(&folder, &mut passes);
        assert!(file.exists());
        settle(&folder, &mut passes);

        std::fs::remove_file(&boundary).unwrap();
        passes.run(&folder, false).unwrap();
        assert!(!file.exists(), "the next pass left the file in place");
    }

    #[test]
    fn a_quiet_watch_pass_puts_back_a_deleted_settings_file() {
        let (_dir, folder, _server, mut passes) = watched_notes(&["a.md"]);
        let path = folder.root.join(STATE_DIR).join(SETTINGS_FILE);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        passes.run(&folder, false).unwrap();
        assert_eq!(rendered(), 0, "the pass pulled");
        assert_eq!(std::fs::read_to_string(&path).ok(), Some(text));
    }

    #[test]
    fn a_settings_edit_to_a_folder_a_trash_holds_waits_until_the_trash_is_answered() {
        let (_dir, folder, server, _passes) = watched_notes(&["a.md"]);
        let path = folder.root.join(STATE_DIR).join(SETTINGS_FILE);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("{text}defaults:\n  tier: library\n")).unwrap();
        let door = format!("/folders/{}", folder.folder);
        let held = {
            let conn = folder.core.conn().unwrap();
            folder
                .core
                .hold_removing(
                    &conn,
                    vec![folder.folder.clone()],
                    crate::store::Removing::Trash,
                )
                .unwrap()
        };
        let report = folder.send_settings_edit().unwrap();
        assert!(
            report.flagged.as_deref().is_some_and(
                |flag| flag.contains("not sent yet") && flag.contains("being moved to the bin")
            ),
            "{report:?}"
        );
        assert!(server.seen(&door).is_empty());

        // The witness: once the trash is answered, the same edit is sent.
        drop(held);
        folder.send_settings_edit().unwrap();
        assert_eq!(server.seen(&door).len(), 1);
    }

    #[test]
    fn a_watch_pass_pulls_again_while_an_edge_end_is_unheld() {
        let (dir, folder, server, mut passes) = watched_notes(&["a.md"]);
        let gone = "01a00000-0000-7000-8000-0000000000e9";
        server.on(
            "/items/bulk-get",
            vec![crate::scripted::certified(crate::scripted::json(
                200,
                r#"{"data":[],"metadata":[],"listed":[]}"#,
            ))],
        );
        {
            let conn = folder.core.conn().unwrap();
            let item_id = state::bound_at(&conn, "a.md").unwrap().unwrap().item_id;
            crate::store::put_server_edge(
                &conn,
                &crate::store::testing::wire_edge("about-gone", &item_id, gone, "about"),
            )
            .unwrap();
        }
        passes.run(&folder, false).unwrap();
        assert!(rendered() > 0);
        assert!(
            std::fs::read_to_string(dir.path().join("a.md"))
                .unwrap()
                .contains(gone)
        );
        // The server holds no such item, so each pull asks for it again.
        let end = "/items/bulk-get";
        for full in [false, true, false] {
            let asked = server.seen(end).len();
            passes.run(&folder, full).unwrap();
            assert_eq!(server.seen(end).len(), asked + 1, "full: {full}");
        }

        // The witness: once no line names the end, the passes settle and stop
        // asking for it.
        folder
            .core
            .conn()
            .unwrap()
            .execute("DELETE FROM edges WHERE id = 'about-gone'", [])
            .unwrap();
        settle(&folder, &mut passes);
        let asked = server.seen(end).len();
        passes.run(&folder, true).unwrap();
        assert_eq!(rendered(), 0);
        assert_eq!(server.seen(end).len(), asked);
    }

    /// Moves every journaled delete at `path` past the grace.
    pub(super) fn past_the_grace(folder: &Folder, path: &str) {
        let long_ago = crate::store::iso_at(
            crate::clock::system_time() - RENAME_GRACE - Duration::from_secs(1),
        );
        let conn = folder.core.conn().unwrap();
        let aged = conn
            .execute(
                "UPDATE folder_journal SET missing_since = ?2 WHERE path = ?1",
                [path, long_ago.as_str()],
            )
            .unwrap();
        assert!(aged > 0, "{path} is not journaled");
    }

    pub(super) fn kept(folder: &Folder, path: &str) -> Option<state::Kept> {
        state::journaled(&folder.core.conn().unwrap())
            .unwrap()
            .into_iter()
            .find(|row| row.path == path)
            .and_then(|row| row.kept)
    }

    #[test]
    fn a_file_kept_for_the_folder_it_moved_to_is_looked_for_there_by_a_quick_pass_only_each_minute()
    {
        let (_, _registry) = registry::tests::own_registry();
        let query = serde_json::json!({ "query": {} });
        let (from, a) = folder_with("01a00000-0000-7000-8000-0000000000b1", query.clone(), None);
        let (to, b) = folder_with("01a00000-0000-7000-8000-0000000000b2", query, None);
        b.scan().unwrap();
        std::fs::write(from.path().join("photo.bin"), [7, 7, 7]).unwrap();
        assert_eq!(a.scan().unwrap().created, 1);
        landed(&a, "photo.bin");
        std::fs::rename(from.path().join("photo.bin"), to.path().join("photo.bin")).unwrap();
        assert_eq!(a.scan().unwrap().missing, 1);
        past_the_grace(&a, "photo.bin");
        peers_walked();

        // The witness: deciding walks the other folder, even in a quick pass.
        let decided = a.scan_watching(false, QUICK).unwrap();
        assert_eq!(peers_walked(), 1);
        assert_eq!(decided.moved_away, 0, "{decided:?}");
        assert_eq!(kept(&a, "photo.bin"), Some(state::Kept::Arriving));

        let quick = a.scan_watching(false, QUICK).unwrap();
        assert_eq!(
            peers_walked(),
            0,
            "a quick pass walked the other folder for a file the last sweep kept"
        );
        assert!(quick.unsure.is_empty(), "{quick:?}");
        let pulled = a.pull().unwrap();
        assert_eq!(
            peers_walked(),
            0,
            "a pull walked the other folder for a missing file"
        );
        assert_eq!(pulled.elsewhere, 1, "{pulled:?}");
        assert!(!from.path().join("photo.bin").exists());

        a.age_kept_look(KEPT_LOOK);
        a.scan_watching(false, QUICK).unwrap();
        assert_eq!(
            peers_walked(),
            1,
            "a quick pass a minute after the last look did not look again"
        );
        assert_eq!(kept(&a, "photo.bin"), Some(state::Kept::Arriving));

        a.scan().unwrap();
        assert_eq!(peers_walked(), 1, "a full pass did not look again");
        assert_eq!(kept(&a, "photo.bin"), Some(state::Kept::Arriving));
    }

    #[test]
    fn a_pull_writes_a_file_for_a_pinned_item_the_server_did_not_list() {
        use crate::store::{self, meta_set};
        let (dir, folder) = folder_with(
            "01a00000-0000-7000-8000-0000000000c2",
            serde_json::json!({ "query": {} }),
            None,
        );
        {
            let conn = folder.core.conn().unwrap();
            meta_set(&conn, store::META_EVENT_CURSOR, "10").unwrap();
            meta_set(&conn, crate::reach::FENCE, crate::scripted::FENCE).unwrap();
            meta_set(&conn, store::META_INSTANCE_ID, crate::scripted::INSTANCE).unwrap();
            meta_set(&conn, store::META_SLICE_TYPES, "[\"core.note\"]").unwrap();
            meta_set(&conn, store::META_SLICE_TIER, "library").unwrap();
            let catalog = crate::catalog::load(&conn).unwrap();
            for (id, title, listed) in [
                ("01a00000-0000-7000-8000-0000000027b1", "Shown", true),
                ("01a00000-0000-7000-8000-0000000027b2", "Hidden", false),
            ] {
                let row = store::testing::note(id, title, "words", "2026-01-01T00:00:00Z");
                if !listed {
                    store::pin(&conn, id).unwrap();
                }
                crate::reach::set_listed(&conn, id, listed).unwrap();
                store::put_server_item(&conn, &row, None, &catalog).unwrap();
            }
        }
        let pulled = folder.pull().unwrap();
        assert!(
            dir.path().join("Shown.md").is_file() && dir.path().join("Hidden.md").is_file(),
            "{pulled:?}"
        );
    }

    #[test]
    fn a_pull_writes_back_no_missing_file_the_sweep_holds_as_unsure() {
        let (registry, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_with(
            "01a00000-0000-7000-8000-0000000000c1",
            serde_json::json!({ "query": {} }),
            None,
        );
        let names = ["restored.txt", "held.txt", "graced.txt"];
        for name in names {
            std::fs::write(dir.path().join(name), format!("{name} words\n")).unwrap();
        }
        assert_eq!(folder.scan().unwrap().created, 3);
        let [restored, held_id, graced] = names.map(|name| landed(&folder, name));

        // The witness: a missing file no other folder holds is written back
        // with its item's change.
        std::fs::remove_file(dir.path().join("restored.txt")).unwrap();
        assert_eq!(folder.scan().unwrap().missing, 1);
        changed_elsewhere(&folder, &restored, "changed elsewhere");
        let pulled = folder.pull().unwrap();
        assert!(dir.path().join("restored.txt").exists(), "{pulled:?}");
        assert_eq!(pulled.revived, 1, "{pulled:?}");

        for name in ["held.txt", "graced.txt"] {
            std::fs::remove_file(dir.path().join(name)).unwrap();
        }
        assert_eq!(folder.scan().unwrap().missing, 2);
        past_the_grace(&folder, "held.txt");
        std::fs::write(registry.path(), "not a registry").unwrap();
        let held = folder.scan().unwrap();
        assert_eq!(
            held.unsure
                .iter()
                .map(|file| file.path.as_str())
                .collect::<Vec<_>>(),
            ["held.txt"],
            "{held:?}"
        );
        assert!(matches!(
            kept(&folder, "held.txt"),
            Some(state::Kept::Unsure(_))
        ));
        let quick = folder.scan_watching(false, QUICK).unwrap();
        assert_eq!(
            quick.unsure, held.unsure,
            "a quick pass forgot why it holds"
        );
        for id in [&held_id, &graced] {
            changed_elsewhere(&folder, id, "changed elsewhere");
        }

        // Past the grace or inside it, a file that may have moved to a folder
        // the registry no longer names stays unwritten.
        let pulled = folder.pull().unwrap();
        for name in ["held.txt", "graced.txt"] {
            assert!(
                !dir.path().join(name).exists(),
                "{name}, whose move cannot be told, was written back: {pulled:?}"
            );
        }
        assert_eq!(pulled.revived, 0, "{pulled:?}");
        assert_eq!(pulled.elsewhere, 0, "{pulled:?}");
    }

    /// A sweep of one deleted note, held after it has found nothing changed,
    /// while `change` is made to the note's item as another device's change
    /// heard by a follow would make it. Answers the sweep's report, with the
    /// folder and the note's directory and item.
    #[cfg(debug_assertions)]
    fn sweep_while_changed(
        folder_id: &str,
        change: impl Fn(&Folder, &str) + Sync,
    ) -> (tempfile::TempDir, Folder, String, ScanReport) {
        let (dir, folder) = folder_with(folder_id, serde_json::json!({ "query": {} }), None);
        std::fs::write(dir.path().join("note.md"), "the person's words\n").unwrap();
        assert_eq!(folder.scan().unwrap().created, 1);
        let id = landed(&folder, "note.md");
        // The file the pull writes is what the folder has agreed it shows.
        folder.pull().unwrap();
        std::fs::remove_file(dir.path().join("note.md")).unwrap();
        assert_eq!(folder.scan().unwrap().missing, 1);
        past_the_grace(&folder, "note.md");

        // A follow applies another device's change once the sweep has
        // found nothing changed and before it queues the delete.
        let point = &format!("folder-sweep-decided:{id}");
        crate::fault::arm(point);
        // The sweep stays on this thread, which holds this test's registry.
        let swept = std::thread::scope(|scope| {
            let following = scope.spawn(|| {
                let waited = std::time::Instant::now();
                while crate::fault::waiting(point) == 0 {
                    if waited.elapsed() > Duration::from_secs(10) {
                        crate::fault::release(point);
                        panic!("the sweep never decided");
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                change(&folder, &id);
                crate::fault::release(point);
            });
            let swept = folder.scan();
            following.join().unwrap();
            swept
        })
        .unwrap();
        (dir, folder, id, swept)
    }

    pub(super) fn deletes_queued(folder: &Folder) -> Vec<Option<i64>> {
        folder
            .core
            .queue()
            .unwrap()
            .into_iter()
            .filter(|write| write.kind == crate::model::WriteKind::DeleteItem)
            .map(|write| write.base_version)
            .collect()
    }

    /// A note's file as a pull wrote it, then the folder taken off this
    /// machine and added again over the same directory, as `folders remove`
    /// and `folders add` leave it: the file is byte for byte its item's
    /// render, and the new copy never wrote it.
    fn added_over_its_render() -> (ScannedDir, Folder, String) {
        added_over_its_render_behind(0)
    }

    /// As `added_over_its_render`, with the item `behind` versions past the
    /// file's line when the new copy first holds it, through changes in
    /// nothing the file shows.
    fn added_over_its_render_behind(behind: i64) -> (ScannedDir, Folder, String) {
        added_over_its_render_as(Over {
            behind,
            ..Over::default()
        })
    }

    /// How `added_over_its_render_as` sets the file up.
    struct Over {
        /// The new copy's folder settings.
        settings: Value,
        behind: i64,
        /// The item archived before the earlier copy wrote its file.
        archived: bool,
        /// A change made to the file while no copy watched it.
        edit: Edit,
    }

    type Edit = fn(String) -> String;

    impl Default for Over {
        fn default() -> Self {
            Over {
                settings: serde_json::json!({ "query": {} }),
                behind: 0,
                archived: false,
                edit: |text| text,
            }
        }
    }

    fn added_over_its_render_as(over: Over) -> (ScannedDir, Folder, String) {
        const FOLDER: &str = "01a00000-0000-7000-8000-000000000001";
        let behind = over.behind;
        let (dir, folder) = answered_notes(&["a.md"]);
        let id = id_at(&folder, "a.md");
        if over.archived {
            folder
                .core
                .conn()
                .unwrap()
                .execute("UPDATE items SET state = 'archived' WHERE id = ?1", [&id])
                .unwrap();
        }
        folder.pull().unwrap();
        let rendered = std::fs::read(dir.path().join("a.md")).unwrap();
        assert!(
            String::from_utf8_lossy(&rendered).contains(&id),
            "the pull wrote no id line"
        );
        assert_eq!(
            String::from_utf8_lossy(&rendered).contains("state: archived\n"),
            over.archived,
            "{}",
            String::from_utf8_lossy(&rendered)
        );
        // The row as the new copy's hydration brings it back.
        let (columns, row) = {
            let conn = folder.core.conn().unwrap();
            let mut read = conn.prepare("SELECT * FROM items WHERE id = ?1").unwrap();
            let columns: Vec<String> = read.column_names().map(|c| c.to_string()).collect();
            let row = read
                .query_row([&id], |row| {
                    (0..columns.len())
                        .map(|at| row.get::<_, rusqlite::types::Value>(at))
                        .collect::<rusqlite::Result<Vec<_>>>()
                })
                .unwrap();
            (columns, row)
        };
        drop(folder);
        std::fs::remove_dir_all(dir.path().join(STATE_DIR)).unwrap();
        let rendered = (over.edit)(String::from_utf8(rendered).unwrap()).into_bytes();
        std::fs::write(dir.path().join("a.md"), &rendered).unwrap();

        let folder = folder_over(dir.path(), FOLDER, over.settings, None);
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                &format!(
                    "INSERT INTO items ({}) VALUES ({})",
                    columns.join(", "),
                    vec!["?"; columns.len()].join(", ")
                ),
                rusqlite::params_from_iter(row),
            )
            .unwrap();
        let ahead = |folder: &Folder| {
            folder
                .core
                .conn()
                .unwrap()
                .execute(
                    "UPDATE items SET version = 1 + ?1 WHERE id = ?2",
                    rusqlite::params![behind, id],
                )
                .unwrap();
        };
        ahead(&folder);
        let scanned = folder.scan().unwrap();
        assert_eq!((scanned.created, scanned.unchanged), (0, 1), "{scanned:?}");
        landed(&folder, "a.md");
        ahead(&folder);
        let pulled = folder.pull().unwrap();
        // The witness that the file is the render: the pull leaves it as it is.
        assert_eq!(pulled.written + pulled.rewritten, 0, "{pulled:?}");
        assert_eq!(std::fs::read(dir.path().join("a.md")).unwrap(), rendered);
        (dir, folder, id)
    }

    #[test]
    fn a_sweep_trashes_the_item_of_a_file_it_found_as_its_render() {
        let (dir, folder, id) = added_over_its_render();
        std::fs::remove_file(dir.path().join("a.md")).unwrap();
        assert_eq!(folder.scan().unwrap().missing, 1);
        past_the_grace(&folder, "a.md");
        let swept = folder.scan().unwrap();
        assert_eq!(
            swept.trashed,
            ["a.md"],
            "the person's delete was held as a change made elsewhere: {swept:?}"
        );
        assert_eq!(deletes_queued(&folder).len(), 1);
        let conn = folder.core.conn().unwrap();
        assert!(state::bound_at(&conn, "a.md").unwrap().is_none());
        assert!(state::journaled(&conn).unwrap().is_empty());
        drop(conn);
        assert_eq!(folder.pull().unwrap().written, 0);
        assert!(!dir.path().join("a.md").exists(), "{id} was written back");
    }

    #[test]
    fn a_sweep_trashes_the_item_of_a_found_file_the_person_commented_once_they_delete_it() {
        let (dir, folder, _) = added_over_its_render_as(Over {
            edit: |text| text.replacen("---\n", "---\n# remember to ring Sam\n", 1),
            ..Over::default()
        });
        std::fs::remove_file(dir.path().join("a.md")).unwrap();
        assert_eq!(folder.scan().unwrap().missing, 1);
        let pulled = folder.pull().unwrap();
        assert_eq!(
            pulled.revived + pulled.written + pulled.rewritten,
            0,
            "{pulled:?}"
        );
        past_the_grace(&folder, "a.md");
        let swept = folder.scan().unwrap();
        assert_eq!(swept.trashed, ["a.md"], "{swept:?}");
        assert_eq!(deletes_queued(&folder).len(), 1);
    }

    #[test]
    fn a_sweep_trashes_the_item_of_a_file_found_as_its_render_with_no_line_of_its_own() {
        let (dir, folder, _) = added_over_its_render();
        // As a build that recorded neither the bytes nor the own-field lines
        // of such a file left its binding.
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                "UPDATE folder_files SET own = NULL, written_hash = NULL WHERE path = 'a.md'",
                [],
            )
            .unwrap();
        std::fs::remove_file(dir.path().join("a.md")).unwrap();
        assert_eq!(folder.scan().unwrap().missing, 1);
        let pulled = folder.pull().unwrap();
        assert_eq!(
            (pulled.revived, pulled.written + pulled.rewritten),
            (0, 0),
            "the person's delete was written back as a change made elsewhere: {pulled:?}"
        );
        assert!(!dir.path().join("a.md").exists());
        past_the_grace(&folder, "a.md");
        let swept = folder.scan().unwrap();
        assert_eq!(swept.trashed, ["a.md"], "{swept:?}");
        assert_eq!(deletes_queued(&folder).len(), 1);
    }

    fn binned_elsewhere(folder: &Folder, id: &str) {
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                "UPDATE items SET state = 'trashed', version = version + 1 WHERE id = ?1",
                [id],
            )
            .unwrap();
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_confirm_reports_a_paused_removal_the_volume_refused_and_keeps_it_paused() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_with(
            "01a00000-0000-7000-8000-00000000c6a1",
            serde_json::json!({
                "query": {},
                "removal_threshold": { "files": 0, "fraction": 0.0, "ceiling": 0 }
            }),
            None,
        );
        drop_notes(dir.path(), &["a.md", "b.md"]);
        assert_eq!(folder.scan().unwrap().created, 2);
        let items = [landed(&folder, "a.md"), landed(&folder, "b.md")];
        folder.pull().unwrap();
        for id in &items {
            binned_elsewhere(&folder, id);
        }
        assert_eq!(folder.pull().unwrap().paused, 2);
        let paused = || state::paused(&folder.core.conn().unwrap(), state::Removal::Pull).unwrap();

        let refused = {
            let _unsupported = crate::fault::fail_on_this_thread("rename-new-unsupported");
            folder.confirm().unwrap()
        };
        assert_eq!(refused.removed, 0, "{refused:?}");
        let mut paths: Vec<&str> = refused
            .refused
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        paths.sort_unstable();
        assert_eq!(paths, ["a.md", "b.md"], "{refused:?}");
        assert!(
            refused.refused.iter().all(|file| file
                .reason
                .contains("rename a file without replacing another")),
            "{refused:?}"
        );
        assert_eq!(paused().len(), 2);
        assert!(dir.path().join("a.md").exists() && dir.path().join("b.md").exists());

        // The witness: where the volume takes them, the same confirm does.
        let confirmed = folder.confirm().unwrap();
        assert_eq!(confirmed.removed, 2, "{confirmed:?}");
        assert!(confirmed.refused.is_empty(), "{confirmed:?}");
        assert!(paused().is_empty());
        assert!(!dir.path().join("a.md").exists());
        assert!(
            std::fs::read_dir(dir.path())
                .unwrap()
                .all(|entry| !super::landing::is_reserved(std::path::Path::new(
                    &entry.unwrap().file_name()
                ))),
            "a confirmed removal left what it removed under a reserved name"
        );
    }

    #[test]
    fn a_pull_removes_a_file_it_found_as_its_render_at_an_older_line_once_the_item_is_binned() {
        let (dir, folder, id) = added_over_its_render_behind(1);
        let file = std::fs::read_to_string(dir.path().join("a.md")).unwrap();
        assert!(
            file.contains("marfa_version: 1\n"),
            "the file does not show an older line, so nothing below is about one: {file}"
        );
        binned_elsewhere(&folder, &id);
        let pulled = folder.pull().unwrap();
        assert_eq!(
            (pulled.removed, pulled.kept),
            (1, 0),
            "the file of an item in the bin stayed: {pulled:?}"
        );
        assert!(!dir.path().join("a.md").exists());
        let scanned = folder.scan().unwrap();
        assert_eq!((scanned.lost, scanned.missing), (0, 0), "{scanned:?}");
    }

    #[test]
    fn a_pull_removes_a_file_found_as_its_render_before_its_item_moved_on_once_the_item_is_binned()
    {
        let (dir, folder, id) = added_over_its_render();
        // As a build that recorded neither the bytes nor the own-field lines
        // of such a file left its binding.
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                "UPDATE folder_files SET own = NULL, written_hash = NULL WHERE path = 'a.md'",
                [],
            )
            .unwrap();
        let before = std::fs::read(dir.path().join("a.md")).unwrap();
        // Another device changes the item in nothing the file shows.
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                "UPDATE items SET version = version + 1 WHERE id = ?1",
                [&id],
            )
            .unwrap();
        let pulled = folder.pull().unwrap();
        assert_eq!(pulled.written + pulled.rewritten, 0, "{pulled:?}");
        assert_eq!(std::fs::read(dir.path().join("a.md")).unwrap(), before);
        binned_elsewhere(&folder, &id);
        let pulled = folder.pull().unwrap();
        assert_eq!(
            (pulled.removed, pulled.kept),
            (1, 0),
            "the file of an item in the bin stayed: {pulled:?}"
        );
        assert!(!dir.path().join("a.md").exists());
        let scanned = folder.scan().unwrap();
        assert_eq!((scanned.lost, scanned.missing), (0, 0), "{scanned:?}");
    }

    #[test]
    fn a_pull_removes_a_file_found_as_its_render_whose_item_was_binned_before_it_recorded_it() {
        for behind in [0, 1] {
            let (dir, folder, id) = added_over_its_render_behind(behind);
            // As a build that recorded neither the bytes nor the own-field
            // lines of such a file left its binding, or as a pass whose scan
            // took the file in before the bin reached the copy.
            folder
                .core
                .conn()
                .unwrap()
                .execute(
                    "UPDATE folder_files SET own = NULL, written_hash = NULL WHERE path = 'a.md'",
                    [],
                )
                .unwrap();
            binned_elsewhere(&folder, &id);
            let pulled = folder.pull().unwrap();
            assert_eq!(
                (pulled.removed, pulled.kept),
                (1, 0),
                "the file of an item in the bin stayed {behind} behind: {pulled:?}"
            );
            assert!(!dir.path().join("a.md").exists());
            let scanned = folder.scan().unwrap();
            assert_eq!((scanned.lost, scanned.missing), (0, 0), "{scanned:?}");
        }
    }

    #[test]
    fn a_pull_keeps_a_file_found_as_its_render_and_then_changed_once_the_item_is_binned() {
        let (dir, folder, id) = added_over_its_render();
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                "UPDATE folder_files SET own = NULL, written_hash = NULL WHERE path = 'a.md'",
                [],
            )
            .unwrap();
        binned_elsewhere(&folder, &id);
        // The person's edit, saved after the scan read the file.
        let path = dir.path().join("a.md");
        let edited = format!("{}\nMore.\n", std::fs::read_to_string(&path).unwrap());
        std::fs::write(&path, &edited).unwrap();
        let pulled = folder.pull().unwrap();
        assert_eq!(
            (pulled.removed, pulled.kept),
            (0, 1),
            "the person's edit was taken away: {pulled:?}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);
    }

    #[test]
    fn a_pull_keeps_a_file_the_person_reformatted_once_the_item_is_binned() {
        for behind in [0, 1] {
            let (dir, folder) = answered_notes(&["a.md"]);
            let id = id_at(&folder, "a.md");
            assert_eq!(folder.pull().unwrap().rewritten, 1);
            // A change in what the item holds would be the person's edit:
            // this one changes only how the file says it.
            let path = dir.path().join("a.md");
            let reformatted = std::fs::read_to_string(&path)
                .unwrap()
                .replace("title: a.md\n", "title: \"a.md\"\n");
            assert!(reformatted.contains("\"a.md\""), "{reformatted}");
            std::fs::write(&path, &reformatted).unwrap();
            let scanned = folder.scan().unwrap();
            assert_eq!((scanned.updated, scanned.unchanged), (0, 1), "{scanned:?}");
            landed(&folder, "a.md");
            folder
                .core
                .conn()
                .unwrap()
                .execute(
                    "UPDATE items SET version = 1 + ?1 WHERE id = ?2",
                    rusqlite::params![behind, id],
                )
                .unwrap();
            let pulled = folder.pull().unwrap();
            assert_eq!(
                pulled.written + pulled.rewritten,
                0,
                "the pull wrote over the reformatting, so nothing below is about it: {pulled:?}"
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), reformatted);
            binned_elsewhere(&folder, &id);
            let pulled = folder.pull().unwrap();
            assert_eq!(
                (pulled.removed, pulled.kept),
                (0, 1),
                "a file the person changed was taken away {behind} behind: {pulled:?}"
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), reformatted);
        }
    }

    #[test]
    fn a_pull_removes_a_file_it_found_as_its_render_once_the_item_is_binned() {
        let (dir, folder, id) = added_over_its_render();
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                "UPDATE items SET state = 'trashed', version = version + 1 WHERE id = ?1",
                [&id],
            )
            .unwrap();
        let pulled = folder.pull().unwrap();
        assert_eq!(
            (pulled.removed, pulled.kept),
            (1, 0),
            "the file of an item in the bin stayed: {pulled:?}"
        );
        assert!(!dir.path().join("a.md").exists());
        let scanned = folder.scan().unwrap();
        assert_eq!((scanned.lost, scanned.missing), (0, 0), "{scanned:?}");
    }

    /// The binding as a build that recorded neither the bytes nor the
    /// own-field lines of a found file left it.
    fn unrecorded(folder: &Folder) {
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                "UPDATE folder_files SET own = NULL, written_hash = NULL WHERE path = 'a.md'",
                [],
            )
            .unwrap();
    }

    #[test]
    fn a_pull_keeps_a_found_file_the_person_commented_or_left_an_empty_property_in_once_binned() {
        let edits: [(&str, Edit, (usize, usize)); 4] = [
            // The witness: the same file unchanged is removed.
            ("unchanged", |text| text, (1, 0)),
            (
                "a comment",
                |text| text.replacen("---\n", "---\n# remember to ring Sam\n", 1),
                (0, 1),
            ),
            (
                "an empty property",
                |text| text.replacen("---\n", "---\ndue:\n", 1),
                (0, 1),
            ),
            (
                "a second YAML document",
                |text| {
                    let end = text[4..].find("---\n").unwrap() + 4;
                    format!("{}...\nnote: ring Sam\n{}", &text[..end], &text[end..])
                },
                (0, 1),
            ),
        ];
        let mut wrong = Vec::new();
        for (named, edit, expected) in edits {
            for before_the_fix in [false, true] {
                let (dir, folder, id) = added_over_its_render_as(Over {
                    edit,
                    ..Over::default()
                });
                let path = dir.path().join("a.md");
                let found = std::fs::read_to_string(&path).unwrap();
                if before_the_fix {
                    unrecorded(&folder);
                }
                binned_elsewhere(&folder, &id);
                let pulled = folder.pull().unwrap();
                let left = std::fs::read_to_string(&path).ok();
                if (pulled.removed, pulled.kept) != expected
                    || left != (expected.1 == 1).then(|| found.clone())
                {
                    wrong.push(format!(
                        "a found file with {named}, recorded before the fix: {before_the_fix}: \
                         removed {}, kept {}\n{found}",
                        pulled.removed, pulled.kept
                    ));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn a_pull_removes_a_found_file_whose_item_leaves_by_its_state() {
        // Archived out of a query for active items, and binned from a file
        // that shows it archived.
        let cases: [(&str, Value, bool, &str); 2] = [
            (
                "archived",
                serde_json::json!({ "query": { "state": ["active"] } }),
                false,
                "archived",
            ),
            (
                "binned",
                serde_json::json!({ "query": {} }),
                true,
                "trashed",
            ),
        ];
        let mut wrong = Vec::new();
        for (named, settings, archived, state) in cases {
            let (dir, folder, id) = added_over_its_render_as(Over {
                settings,
                archived,
                ..Over::default()
            });
            unrecorded(&folder);
            folder
                .core
                .conn()
                .unwrap()
                .execute(
                    "UPDATE items SET state = ?1, version = version + 1 WHERE id = ?2",
                    [state, &id],
                )
                .unwrap();
            let pulled = folder.pull().unwrap();
            if (pulled.removed, pulled.kept) != (1, 0) || dir.path().join("a.md").exists() {
                wrong.push(format!(
                    "the file of an item {named} elsewhere stayed: removed {}, kept {}",
                    pulled.removed, pulled.kept
                ));
                continue;
            }
            let scanned = folder.scan().unwrap();
            assert_eq!((scanned.lost, scanned.missing), (0, 0), "{scanned:?}");
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// A new file `new.md` made in a folder of active notes, whose line says
    /// `state`, created and answered, with the pulls that follow.
    pub(super) fn new_file_in_active_folder(state_line: &str) -> (ScannedDir, Folder, String) {
        let (dir, folder) = scanned_folder_with(
            serde_json::json!({ "query": { "state": ["active"] } }),
            None,
        );
        std::fs::write(
            dir.path().join("new.md"),
            format!("---\ntitle: new\n{state_line}---\nbody\n"),
        )
        .unwrap();
        assert_eq!(folder.scan().unwrap().created, 1);
        folder.scan().unwrap();
        let id = landed(&folder, "new.md");
        folder
            .core
            .conn()
            .unwrap()
            .execute("DELETE FROM queue", [])
            .unwrap();
        (dir, folder, id)
    }

    pub(super) fn set_item_state(folder: &Folder, id: &str, state: &str) {
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                "UPDATE items SET state = ?1, version = version + 1 WHERE id = ?2",
                [state, id],
            )
            .unwrap();
    }

    #[test]
    fn a_new_file_whose_state_the_query_does_not_hold_stays_unmatched() {
        for line in ["state: archived\n", ""] {
            // Without a state line the folder of archived items holds no
            // new file's item, which starts active.
            let (dir, folder, id) = if line.is_empty() {
                let (dir, folder) = scanned_folder_with(
                    serde_json::json!({ "query": { "state": ["archived"] } }),
                    None,
                );
                std::fs::write(dir.path().join("new.md"), "---\ntitle: new\n---\nbody\n").unwrap();
                assert_eq!(folder.scan().unwrap().created, 1);
                folder.scan().unwrap();
                let id = landed(&folder, "new.md");
                (dir, folder, id)
            } else {
                new_file_in_active_folder(line)
            };
            for _ in 0..2 {
                let pulled = folder.pull().unwrap();
                assert_eq!(
                    (pulled.removed, pulled.unmatched),
                    (0, 1),
                    "{line:?} {pulled:?}"
                );
                assert!(dir.path().join("new.md").exists(), "{line:?}");
            }
            let kept = folder.unmatched_files().unwrap();
            assert_eq!(kept.len(), 1, "{line:?}");
            assert_eq!(kept[0].item_id.as_deref(), Some(id.as_str()));
        }
    }

    #[test]
    fn a_new_file_stays_through_the_server_echoing_its_create_as_active() {
        // The server answers the create before the state change that follows
        // it, so the copy shows the item active while that change waits.
        let (dir, folder, id) = new_file_in_active_folder("state: archived\n");
        set_item_state(&folder, &id, "active");
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                "INSERT INTO queue (id, kind, item_id, idempotency_key, payload, queued_at)
                 VALUES ('t1', 'transition_item', ?1, 'k1', '{}', '2026-01-01T00:00:00Z')",
                [&id],
            )
            .unwrap();
        let before = std::fs::read(dir.path().join("new.md")).unwrap();
        let pulled = folder.pull().unwrap();
        assert_eq!((pulled.rewritten, pulled.removed), (0, 0), "{pulled:?}");
        assert_eq!(std::fs::read(dir.path().join("new.md")).unwrap(), before);
        // The change lands.
        folder
            .core
            .conn()
            .unwrap()
            .execute("DELETE FROM queue", [])
            .unwrap();
        set_item_state(&folder, &id, "archived");
        let pulled = folder.pull().unwrap();
        assert_eq!((pulled.removed, pulled.unmatched), (0, 1), "{pulled:?}");
        assert_eq!(std::fs::read(dir.path().join("new.md")).unwrap(), before);
    }

    #[test]
    fn a_new_file_that_the_query_holds_once_is_removed_when_it_leaves() {
        let (dir, folder, id) = new_file_in_active_folder("state: archived\n");
        assert_eq!(folder.pull().unwrap().unmatched, 1);
        // The server moves it into the query, and a pull sees it there.
        set_item_state(&folder, &id, "active");
        let pulled = folder.pull().unwrap();
        assert_eq!(pulled.unmatched, 0, "{pulled:?}");
        assert!(dir.path().join("new.md").exists());
        // Out again, it is an existing member leaving.
        set_item_state(&folder, &id, "archived");
        let pulled = folder.pull().unwrap();
        assert_eq!((pulled.removed, pulled.unmatched), (1, 0), "{pulled:?}");
        assert!(!dir.path().join("new.md").exists());
    }

    #[test]
    fn a_new_file_outside_the_query_by_state_is_no_longer_unmatched_once_trashed() {
        let (_dir, folder, id) = new_file_in_active_folder("state: archived\n");
        assert_eq!(folder.pull().unwrap().unmatched, 1);
        set_item_state(&folder, &id, "trashed");
        assert_eq!(folder.pull().unwrap().unmatched, 0);
        assert!(
            state::new_outside_state(&folder.core.conn().unwrap())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_new_file_item_stays_where_the_query_holds_only_archived() {
        let (dir, folder) = scanned_folder_with(
            serde_json::json!({ "query": { "state": ["archived"] } }),
            None,
        );
        std::fs::write(dir.path().join("pic.png"), [7, 7, 5]).unwrap();
        assert_eq!(folder.scan().unwrap().created, 1);
        folder.scan().unwrap();
        let id = landed(&folder, "pic.png");
        let item = folder.core.get(&id).unwrap().unwrap();
        assert!(
            item.r#type.starts_with("core.file"),
            "{}: not a file item",
            item.r#type
        );
        for _ in 0..2 {
            let pulled = folder.pull().unwrap();
            assert_eq!((pulled.removed, pulled.unmatched), (0, 1), "{pulled:?}");
            assert!(dir.path().join("pic.png").exists());
        }
    }

    #[test]
    fn a_new_file_record_outlasts_its_item_being_absent_from_the_copy() {
        let (dir, folder, id) = new_file_in_active_folder("state: archived\n");
        let conn = folder.core.conn().unwrap();
        conn.execute("DELETE FROM items WHERE id = ?1", [&id])
            .unwrap();
        drop(conn);
        folder.pull().unwrap();
        assert_eq!(
            state::new_outside_state(&folder.core.conn().unwrap()).unwrap(),
            vec![id.clone()],
            "an absent item's entry was pruned"
        );
        assert!(dir.path().join("new.md").exists());
        crate::store::meta_set(
            &folder.core.conn().unwrap(),
            &format!("{}{id}", crate::store::PURGED_PIN),
            "1",
        )
        .unwrap();
        folder.pull().unwrap();
        assert!(
            state::new_outside_state(&folder.core.conn().unwrap())
                .unwrap()
                .is_empty(),
            "a purged item's entry stayed"
        );
    }

    #[test]
    fn a_refused_write_is_not_a_write_that_waits_for_a_new_file() {
        let (_dir, folder, id) = new_file_in_active_folder("state: archived\n");
        assert_eq!(folder.pull().unwrap().unmatched, 1);
        set_item_state(&folder, &id, "active");
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                "INSERT INTO queue (id, kind, item_id, idempotency_key, payload, queued_at, verdict)
                 VALUES ('t1', 'transition_item', ?1, 'k1', '{}', '2026-01-01T00:00:00Z', 'refused')",
                [&id],
            )
            .unwrap();
        let pulled = folder.pull().unwrap();
        assert_eq!(pulled.unmatched, 0, "{pulled:?}");
        assert!(
            state::new_outside_state(&folder.core.conn().unwrap())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn removing_unmatched_takes_a_new_file_outside_the_query_and_ends_its_record() {
        let (dir, folder, id) = new_file_in_active_folder("state: archived\n");
        set_item_state(&folder, &id, "archived");
        assert_eq!(folder.pull().unwrap().unmatched, 1);
        // The answered create and state change have settled.
        let conn = folder.core.conn().unwrap();
        let mut row = state::bound_at(&conn, "new.md").unwrap().unwrap();
        row.writes.queued.clear();
        state::bind(&conn, &row).unwrap();
        drop(conn);
        let listed = folder.unmatched_files().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].kept, None, "{listed:?}");
        let done = folder.remove_unmatched(&["new.md".to_string()]).unwrap();
        assert_eq!(done.removed.len(), 1, "{done:?}");
        assert!(done.kept.is_empty(), "{done:?}");
        assert!(!dir.path().join("new.md").exists());
        assert!(
            state::new_outside_state(&folder.core.conn().unwrap())
                .unwrap()
                .is_empty()
        );
        assert!(folder.core.get(&id).unwrap().is_some(), "the item went");
    }

    #[test]
    fn removing_unmatched_keeps_a_new_file_the_person_edited_since_the_scan() {
        let (dir, folder, id) = new_file_in_active_folder("state: archived\n");
        set_item_state(&folder, &id, "archived");
        assert_eq!(folder.pull().unwrap().unmatched, 1);
        let conn = folder.core.conn().unwrap();
        let mut row = state::bound_at(&conn, "new.md").unwrap().unwrap();
        row.writes.queued.clear();
        state::bind(&conn, &row).unwrap();
        drop(conn);
        std::fs::write(
            dir.path().join("new.md"),
            "---\nstate: archived\n---\nedited\n",
        )
        .unwrap();
        let done = folder.remove_unmatched(&["new.md".to_string()]).unwrap();
        assert!(done.removed.is_empty(), "{done:?}");
        assert_eq!(done.kept.len(), 1, "{done:?}");
        assert!(dir.path().join("new.md").exists());
        assert_eq!(
            state::new_outside_state(&folder.core.conn().unwrap()).unwrap(),
            vec![id]
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_sweep_queues_no_delete_of_an_item_changed_elsewhere_while_it_decides() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder, _, swept) =
            sweep_while_changed("01a00000-0000-7000-8000-0000000000c2", |folder, id| {
                changed_elsewhere(folder, id, "changed elsewhere")
            });
        assert_eq!(
            deletes_queued(&folder),
            Vec::<Option<i64>>::new(),
            "a delete was queued over a change the sweep never saw: {swept:?}"
        );
        assert!(swept.trashed.is_empty(), "{swept:?}");
        let pulled = folder.pull().unwrap();
        assert_eq!(pulled.revived, 1, "{pulled:?}");
        assert!(
            std::fs::read_to_string(dir.path().join("note.md"))
                .unwrap()
                .contains("changed elsewhere")
        );
    }

    /// A trash heard during catch-up leaves the item's version unchanged.
    #[cfg(debug_assertions)]
    pub(super) fn trashed_elsewhere(folder: &Folder, item_id: &str) {
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                "UPDATE items SET state = 'trashed', trashed_at = '2026-01-02T00:00:00Z'
                 WHERE id = ?1",
                [item_id],
            )
            .unwrap();
    }

    #[cfg(debug_assertions)]
    pub(super) fn transitions_queued(folder: &Folder, item_id: &str) -> Vec<Value> {
        let conn = folder.core.conn().unwrap();
        let mut statement = conn
            .prepare("SELECT payload FROM queue WHERE kind = 'transition_item' AND item_id = ?1")
            .unwrap();
        statement
            .query_map([item_id], |row| row.get::<_, String>(0))
            .unwrap()
            .map(|payload| serde_json::from_str(&payload.unwrap()).unwrap())
            .collect()
    }

    #[cfg(debug_assertions)]
    pub(super) fn state_held(folder: &Folder, item_id: &str) -> ItemState {
        crate::store::items_by_ids(&folder.core.conn().unwrap(), &[item_id.to_string()])
            .unwrap()
            .pop()
            .unwrap()
            .state
    }

    /// Change the item between the scan's read and its queue admission.
    #[cfg(debug_assertions)]
    fn unarchive_while_changed(
        folder_id: &str,
        change: impl Fn(&Folder, &str) + Sync,
    ) -> (tempfile::TempDir, Folder, String, ScanReport) {
        let (dir, folder) = folder_with(folder_id, serde_json::json!({ "query": {} }), None);
        let path = dir.path().join("note.md");
        std::fs::write(&path, "---\nstate: archived\n---\nthe person's words\n").unwrap();
        assert_eq!(folder.scan().unwrap().created, 1);
        let id = landed(&folder, "note.md");
        folder
            .core
            .conn()
            .unwrap()
            .execute("DELETE FROM queue", [])
            .unwrap();
        folder.pull().unwrap();
        assert_eq!(state_held(&folder, &id), ItemState::Archived);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("state: archived\n"), "{text}");
        std::fs::write(&path, text.replace("state: archived\n", "state: active\n")).unwrap();

        let point = &format!("folder-state-decided:{id}");
        let scanned = scan_while_held(&folder, point, || change(&folder, &id)).unwrap();
        (dir, folder, id, scanned)
    }

    #[cfg(debug_assertions)]
    fn scan_while_held(
        folder: &Folder,
        point: &str,
        change: impl Fn() + Sync,
    ) -> Result<ScanReport> {
        crate::fault::arm(point);
        std::thread::scope(|scope| {
            let following = scope.spawn(|| {
                let waited = std::time::Instant::now();
                while crate::fault::waiting(point) == 0 {
                    if waited.elapsed() > Duration::from_secs(10) {
                        crate::fault::release(point);
                        panic!("the scan never decided the state");
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                change();
                crate::fault::release(point);
            });
            let scanned = folder.scan();
            following.join().unwrap();
            scanned
        })
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_scan_queues_no_unarchive_of_an_item_trashed_elsewhere_while_it_decides() {
        let (_, _registry) = registry::tests::own_registry();
        let (_dir, folder, id, _) =
            unarchive_while_changed("01a00000-0000-7000-8000-00000000e7a1", |_, _| {});
        assert_eq!(
            transitions_queued(&folder, &id),
            [serde_json::json!({ "state": "active", "from": "archived" })]
        );

        let (_dir, folder, id, scanned) =
            unarchive_while_changed("01a00000-0000-7000-8000-00000000e7a2", trashed_elsewhere);
        assert_eq!(
            transitions_queued(&folder, &id),
            Vec::<Value>::new(),
            "an unarchive was queued over a trash the scan never saw: {scanned:?}"
        );
        assert_eq!(state_held(&folder, &id), ItemState::Trashed);
        assert!(
            scanned.flagged.iter().any(|file| file.path == "note.md"
                && file.flag == "refused"
                && file.reason.contains("state_conflict")),
            "{scanned:?}"
        );
        folder.scan().unwrap();
        assert_eq!(transitions_queued(&folder, &id), Vec::<Value>::new());
        assert_eq!(state_held(&folder, &id), ItemState::Trashed);
    }

    #[cfg(debug_assertions)]
    fn assert_refused_state(folder: &Folder, path: &str, id: &str) {
        assert_eq!(bound_paths(folder), [(path.into(), id.into())]);
        let status = folder.status().unwrap();
        assert!(
            status.files.iter().any(|file| file.path == path
                && file.flag == Some("refused")
                && file
                    .reason
                    .as_deref()
                    .is_some_and(|reason| reason.contains("state_conflict"))),
            "{status:?}"
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_refused_state_change_follows_a_rename_and_edit_until_the_file_is_removed() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder, id, _) =
            unarchive_while_changed("01a00000-0000-7000-8000-00000000e7c3", trashed_elsewhere);
        assert_refused_state(&folder, "note.md", &id);
        let path = dir.path().join("renamed.md");
        std::fs::rename(dir.path().join("note.md"), &path).unwrap();
        let original = std::fs::read_to_string(&path).unwrap();
        for text in [
            original.clone(),
            original.replace("state: active", "state: archived"),
        ] {
            if std::fs::read_to_string(&path).unwrap() != text {
                std::fs::write(&path, &text).unwrap();
            }
            assert_eq!(folder.scan().unwrap().created, 0);
            folder.pull().unwrap();
            assert_refused_state(&folder, "renamed.md", &id);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
            assert!(folder.core.queue().unwrap().is_empty());
        }
        std::fs::remove_file(path).unwrap();
        folder.scan().unwrap();
        folder.pull().unwrap();
        assert!(
            folder
                .status()
                .unwrap()
                .files
                .iter()
                .all(|f| f.flag != Some("refused"))
        );
        assert_eq!(state_held(&folder, &id), ItemState::Trashed);
    }

    #[cfg(debug_assertions)]
    fn initial_archive_race(change: impl Fn(&Folder, &str) + Sync) -> (ScannedDir, Folder, String) {
        let (dir, folder) = folder_beside_shelves(serde_json::json!({
            "query": { "types": ["core.note"] },
            "defaults": { "edges": { "in-collection": [SHELF] } }
        }));
        let path = dir.path().join("new.md");
        let text = format!("---\nstate: archived\nchild-of: \"[[{SHELF}]]\"\n---\nmy words\n");
        std::fs::write(&path, &text).unwrap();
        let created_id = || {
            folder
                .core
                .conn()
                .unwrap()
                .query_row(
                    "SELECT item_id FROM queue WHERE kind = 'create_item'",
                    [],
                    |row| row.get::<_, String>(0),
                )
                .unwrap()
        };
        let first = scan_while_held(&folder, "folder-initial-archive:new.md", || {
            change(&folder, &created_id());
        })
        .unwrap();
        let id = created_id();
        assert_eq!(first.created, 1);
        assert_refused_state(&folder, "new.md", &id);
        assert!(transitions_queued(&folder, &id).is_empty());
        assert_eq!(std::fs::read_to_string(path).unwrap(), text);
        (dir, folder, id)
    }

    #[cfg(debug_assertions)]
    fn assert_initial_edges(folder: &Folder, id: &str) {
        let mut expected = [
            ("create", SHELF.into(), "parent-of".into(), id.into()),
            ("create", id.into(), "in-collection".into(), SHELF.into()),
        ];
        expected.sort();
        assert_eq!(queued_edge_writes(folder), expected);
        let placed = folder.placement(id).unwrap().unwrap();
        assert_eq!(placed.properties["path"], "new.md");
        assert!(
            placed.properties["form"]["keys"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["key"] == "child-of")
        );
        assert_eq!(queued_kinds(folder, WriteKind::CreateEdge), 3);
        assert_eq!(queued_kinds(folder, WriteKind::CreateItem), 1);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_concurrent_archive_preserves_the_edges_of_a_new_file() {
        let (_dir, folder, id) = initial_archive_race(|folder, id| {
            set_item_state(folder, id, "archived");
        });
        assert_initial_edges(&folder, &id);
        assert_eq!(folder.scan().unwrap().created, 0);
        assert_initial_edges(&folder, &id);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_refused_initial_archive_binds_the_new_file_on_its_first_scan() {
        let (dir, folder, id) = initial_archive_race(trashed_elsewhere);
        let path = dir.path().join("new.md");
        let text = std::fs::read_to_string(&path).unwrap();
        let refused = state::bound_at(&folder.core.conn().unwrap(), "new.md")
            .unwrap()
            .unwrap()
            .writes;
        assert!(refused.placement_refused());
        assert_eq!(
            refused
                .refused
                .iter()
                .filter(|entry| entry.reason.contains("item_not_found"))
                .count(),
            3
        );
        assert_eq!(queued_kinds(&folder, WriteKind::CreateEdge), 0);
        assert_eq!(folder.scan().unwrap().created, 0);
        assert_eq!(landed(&folder, "new.md"), id);
        folder.pull().unwrap();
        assert_refused_state(&folder, "new.md", &id);
        assert_eq!(std::fs::read_to_string(path).unwrap(), text);
        assert!(transitions_queued(&folder, &id).is_empty());
        assert_eq!(queued_kinds(&folder, WriteKind::CreateEdge), 0);
        assert_eq!(queued_kinds(&folder, WriteKind::CreateItem), 1);
        folder.core.restore_item(&id).unwrap();
        assert_eq!(folder.scan().unwrap().created, 0);
        assert_initial_edges(&folder, &id);
        assert_eq!(folder.scan().unwrap().created, 0);
        assert_initial_edges(&folder, &id);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_sweep_queues_no_delete_of_an_item_whose_tag_changes_while_it_decides() {
        let (_, _registry) = registry::tests::own_registry();
        // The tag a follow adds moves no version, and the file shows it.
        let (dir, folder, id, swept) = sweep_while_changed(
            "01a00000-0000-7000-8000-0000000000c4",
            |folder, id| {
                folder
                    .core
                    .conn()
                    .unwrap()
                    .execute(
                        "INSERT INTO tags (item_id, tag, position) VALUES (?1, 'added-elsewhere', 0)",
                        [id],
                    )
                    .unwrap();
            },
        );
        assert_eq!(
            deletes_queued(&folder),
            Vec::<Option<i64>>::new(),
            "a delete was queued over a tag the sweep never saw: {swept:?}"
        );
        assert!(swept.trashed.is_empty(), "{swept:?}");
        assert_eq!(folder.core.get(&id).unwrap().unwrap().version, 1);
        let pulled = folder.pull().unwrap();
        assert_eq!(pulled.revived, 1, "{pulled:?}");
        assert!(
            std::fs::read_to_string(dir.path().join("note.md"))
                .unwrap()
                .contains("added-elsewhere")
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_sweep_queues_no_delete_of_an_item_whose_edge_changes_while_it_decides() {
        let (_, _registry) = registry::tests::own_registry();
        // The edge a follow adds moves no version, and the file shows it.
        let (dir, folder, _, swept) =
            sweep_while_changed("01a00000-0000-7000-8000-0000000000c6", |folder, id| {
                let other = folder
                    .core
                    .create_item(&crate::model::Draft {
                        r#type: "core.note".into(),
                        properties: serde_json::json!({ "title": "Elsewhere" })
                            .as_object()
                            .unwrap()
                            .clone(),
                        ..Default::default()
                    })
                    .unwrap()
                    .item_id
                    .unwrap();
                folder
                    .core
                    .create_edge(&crate::model::EdgeDraft {
                        from_id: id.to_string(),
                        to_id: other,
                        edge_type: "about".into(),
                        properties: Default::default(),
                        id: None,
                    })
                    .unwrap();
            });
        assert_eq!(
            deletes_queued(&folder),
            Vec::<Option<i64>>::new(),
            "a delete was queued over an edge the sweep never saw: {swept:?}"
        );
        assert!(swept.trashed.is_empty(), "{swept:?}");
        let pulled = folder.pull().unwrap();
        assert_eq!(pulled.revived, 1, "{pulled:?}");
        assert!(
            std::fs::read_to_string(dir.path().join("note.md"))
                .unwrap()
                .contains("Elsewhere")
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_sweep_keeps_the_item_of_a_file_put_back_before_its_turn() {
        // The second case puts back the file the sweep is holding on; the
        // first, the one it has yet to reach.
        for (n, (held, restored)) in [("a.md", "b.md"), ("a.md", "a.md")].into_iter().enumerate() {
            let (_, _registry) = registry::tests::own_registry();
            let (dir, folder) = folder_with(
                &format!("01a00000-0000-7000-8000-0000000000e{n}"),
                serde_json::json!({ "query": {} }),
                None,
            );
            for name in ["a.md", "b.md"] {
                std::fs::write(dir.path().join(name), format!("{name} words\n")).unwrap();
            }
            assert_eq!(folder.scan().unwrap().created, 2);
            let [a, b] = ["a.md", "b.md"].map(|name| landed(&folder, name));
            folder.pull().unwrap();
            for name in ["a.md", "b.md"] {
                std::fs::remove_file(dir.path().join(name)).unwrap();
            }
            assert_eq!(folder.scan().unwrap().missing, 2);
            for name in ["a.md", "b.md"] {
                past_the_grace(&folder, name);
            }
            // Sweeps go by path, so a.md is decided and held on first, with
            // both decisions already made.
            let point = &format!(
                "folder-sweep-decided:{}",
                if held == "a.md" { &a } else { &b }
            );
            crate::fault::arm(point);
            let swept = std::thread::scope(|scope| {
                let putting_back = scope.spawn(|| {
                    let waited = std::time::Instant::now();
                    while crate::fault::waiting(point) == 0 {
                        if waited.elapsed() > Duration::from_secs(10) {
                            crate::fault::release(point);
                            panic!("the sweep never decided");
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    std::fs::write(dir.path().join(restored), "put back\n").unwrap();
                    crate::fault::release(point);
                });
                let swept = folder.scan();
                putting_back.join().unwrap();
                swept
            })
            .unwrap();
            let [kept_id, gone_id] = if restored == "a.md" {
                [&a, &b]
            } else {
                [&b, &a]
            };
            let deleted: Vec<_> = folder
                .core
                .queue()
                .unwrap()
                .into_iter()
                .filter(|write| write.kind == crate::model::WriteKind::DeleteItem)
                .filter_map(|write| write.item_id)
                .collect();
            // The witness is the file still missing, whose item goes.
            assert_eq!(
                &deleted,
                std::slice::from_ref(gone_id),
                "{restored}: {swept:?}"
            );
            assert_eq!(swept.trashed.len(), 1, "{restored}: {swept:?}");
            assert_ne!(
                folder.core.get(kept_id).unwrap().unwrap().state,
                ItemState::Trashed,
                "{restored}: the item of a file put back was trashed"
            );
            let conn = folder.core.conn().unwrap();
            let bound = |path: &str| state::bound_at(&conn, path).unwrap().is_some();
            assert!(bound(restored), "{restored}: its binding was dropped");
            assert!(!bound(if restored == "a.md" { "b.md" } else { "a.md" }));
            drop(conn);
            // The next scan takes the file as in place and clears the journal.
            let again = folder.scan().unwrap();
            assert!(again.trashed.is_empty(), "{restored}: {again:?}");
            assert_eq!(
                std::fs::read_to_string(dir.path().join(restored)).unwrap(),
                "put back\n"
            );
            assert!(
                !state::journaled(&folder.core.conn().unwrap())
                    .unwrap()
                    .iter()
                    .any(|row| row.path == restored),
                "{restored}: still journaled after a scan saw the file"
            );
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_file_put_back_and_then_moved_over_by_another_leaves_no_delete_of_its_item() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_with(
            "01a00000-0000-7000-8000-0000000000e8",
            serde_json::json!({ "query": {} }),
            None,
        );
        for name in ["a.md", "b.md"] {
            std::fs::write(dir.path().join(name), format!("{name} words\n")).unwrap();
        }
        assert_eq!(folder.scan().unwrap().created, 2);
        let [a, b] = ["a.md", "b.md"].map(|name| landed(&folder, name));
        folder.pull().unwrap();
        // As the pull wrote them, so each carries its item's ID.
        let written = ["a.md", "b.md"].map(|name| std::fs::read(dir.path().join(name)).unwrap());
        for name in ["a.md", "b.md"] {
            std::fs::remove_file(dir.path().join(name)).unwrap();
        }
        assert_eq!(folder.scan().unwrap().missing, 2);
        for name in ["a.md", "b.md"] {
            past_the_grace(&folder, name);
        }
        // Both files come back while the sweep holds on the first, so it
        // leaves a.md at its second check and b.md at its first.
        let point = &format!("folder-sweep-decided:{a}");
        crate::fault::arm(point);
        let swept = std::thread::scope(|scope| {
            let putting_back = scope.spawn(|| {
                let waited = std::time::Instant::now();
                while crate::fault::waiting(point) == 0 {
                    if waited.elapsed() > Duration::from_secs(10) {
                        crate::fault::release(point);
                        panic!("the sweep never decided");
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                for (name, bytes) in ["a.md", "b.md"].into_iter().zip(&written) {
                    std::fs::write(dir.path().join(name), bytes).unwrap();
                }
                crate::fault::release(point);
            });
            let swept = folder.scan();
            putting_back.join().unwrap();
            swept
        })
        .unwrap();
        assert!(swept.trashed.is_empty(), "{swept:?}");
        // Before the next scan the person moves a.md aside and b.md onto its
        // name.
        std::fs::rename(dir.path().join("a.md"), dir.path().join("c.md")).unwrap();
        std::fs::rename(dir.path().join("b.md"), dir.path().join("a.md")).unwrap();
        let again = folder.scan().unwrap();
        assert!(again.trashed.is_empty(), "{again:?}");
        // Any later sweep too, with the file of each in place.
        folder.scan().unwrap();
        for id in [&a, &b] {
            assert_ne!(
                folder.core.get(id).unwrap().unwrap().state,
                ItemState::Trashed,
                "the item of a file in place was trashed"
            );
        }
        assert_eq!(
            deletes_queued(&folder),
            Vec::<Option<i64>>::new(),
            "a delete was queued for a file in place: {again:?}"
        );
        assert!(
            state::journaled(&folder.core.conn().unwrap())
                .unwrap()
                .is_empty()
        );
    }

    /// What a person can leave at the path of a missing file that is not a
    /// file the walk takes.
    fn not_a_file_at(dir: &Path, name: &str, kind: usize) {
        let at = dir.join(name);
        let outside = dir.join(STATE_DIR).join("elsewhere");
        match kind {
            0 => std::fs::create_dir(&at).unwrap(),
            1 => {
                std::fs::create_dir(&outside).unwrap();
                std::os::unix::fs::symlink(&outside, &at).unwrap();
            }
            _ => {
                std::fs::write(&outside, "elsewhere\n").unwrap();
                std::os::unix::fs::symlink(&outside, &at).unwrap();
            }
        }
    }

    #[test]
    fn a_sweep_trashes_the_item_of_a_file_replaced_by_what_is_no_file() {
        for kind in 0..3 {
            let (_, _registry) = registry::tests::own_registry();
            let (dir, folder) = folder_with(
                &format!("01a00000-0000-7000-8000-0000000000f{kind}"),
                serde_json::json!({ "query": {} }),
                None,
            );
            std::fs::write(dir.path().join("a.md"), "a words\n").unwrap();
            assert_eq!(folder.scan().unwrap().created, 1);
            let a = landed(&folder, "a.md");
            folder.pull().unwrap();
            std::fs::remove_file(dir.path().join("a.md")).unwrap();
            assert_eq!(folder.scan().unwrap().missing, 1);
            past_the_grace(&folder, "a.md");
            not_a_file_at(dir.path(), "a.md", kind);
            let swept = folder.scan().unwrap();
            assert_eq!(swept.trashed, ["a.md"], "{kind}: {swept:?}");
            assert_eq!(
                deletes_queued(&folder).len(),
                1,
                "{kind}: no delete was queued: {swept:?}"
            );
            let conn = folder.core.conn().unwrap();
            assert!(
                state::bound_at(&conn, "a.md").unwrap().is_none(),
                "{kind}: {a} is still bound"
            );
            assert!(state::journaled(&conn).unwrap().is_empty());
        }
    }

    #[test]
    fn a_confirmed_removal_trashes_the_item_of_a_file_replaced_by_what_is_no_file() {
        for kind in 0..3 {
            let (_, _registry) = registry::tests::own_registry();
            let (dir, folder) = folder_with(
                &format!("01a00000-0000-7000-8000-0000000000f{}", kind + 4),
                serde_json::json!({
                    "query": {},
                    "removal_threshold": { "files": 0, "fraction": 0.0 }
                }),
                None,
            );
            std::fs::write(dir.path().join("a.md"), "a words\n").unwrap();
            assert_eq!(folder.scan().unwrap().created, 1);
            landed(&folder, "a.md");
            folder.pull().unwrap();
            std::fs::remove_file(dir.path().join("a.md")).unwrap();
            assert_eq!(folder.scan().unwrap().missing, 1);
            past_the_grace(&folder, "a.md");
            let held = folder.scan().unwrap();
            assert_eq!(held.paused, 1, "{kind}: {held:?}");
            not_a_file_at(dir.path(), "a.md", kind);
            let confirmed = folder.confirm().unwrap();
            assert_eq!(confirmed.deleted, 1, "{kind}: {confirmed:?}");
            assert_eq!(deletes_queued(&folder).len(), 1, "{kind}");
            assert!(
                state::bound_at(&folder.core.conn().unwrap(), "a.md")
                    .unwrap()
                    .is_none()
            );
        }
    }

    fn creates_queued(folder: &Folder) -> usize {
        folder
            .core
            .queue()
            .unwrap()
            .into_iter()
            .filter(|write| write.kind == crate::model::WriteKind::CreateItem)
            .count()
    }

    fn drop_notes(dir: &Path, names: &[&str]) {
        for name in names {
            std::fs::write(dir.join(name), format!("{name} words\n")).unwrap();
        }
    }

    /// A folder whose first scan has run over one note, so the addition
    /// threshold applies to what comes next.
    fn folder_past_its_first_scan(id: &str, threshold: Value) -> (tempfile::TempDir, Folder) {
        let (dir, folder) = folder_with(
            id,
            serde_json::json!({ "query": {}, "addition_threshold": threshold }),
            None,
        );
        drop_notes(dir.path(), &["first.md"]);
        assert_eq!(folder.scan().unwrap().created, 1);
        (dir, folder)
    }

    #[test]
    fn a_drop_of_new_files_past_the_threshold_is_held_and_confirm_sends_it() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_past_its_first_scan(
            "01a00000-0000-7000-8000-00000000a001",
            serde_json::json!({ "files": 2, "fraction": 0.0 }),
        );
        let before = creates_queued(&folder);
        landed(&folder, "first.md");
        folder.pull().unwrap();
        drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
        let held = folder.scan().unwrap();
        assert_eq!((held.created, held.paused_additions), (0, 3), "{held:?}");
        assert_eq!(creates_queued(&folder), before, "a held file was sent");
        assert!(dir.path().join("a.md").is_file(), "a held file stays");
        let status = folder.status().unwrap();
        assert_eq!(status.paused.additions, 3);
        let flagged: Vec<_> = status
            .files
            .iter()
            .filter(|file| file.flag == Some("addition"))
            .map(|file| (file.path.as_str(), file.status))
            .collect();
        assert_eq!(
            flagged,
            [("a.md", "held"), ("b.md", "held"), ("c.md", "held")]
        );
        let again = folder.scan().unwrap();
        assert_eq!((again.created, again.paused_additions), (0, 3));

        let confirmed = folder.confirm().unwrap();
        assert_eq!(confirmed.added, 3, "{confirmed:?}");
        assert_eq!(creates_queued(&folder), before + 3);
        assert_eq!(folder.status().unwrap().paused.additions, 0);
        assert!(
            state::paused_additions(&folder.core.conn().unwrap())
                .unwrap()
                .is_empty()
        );
        // Nothing is held again by the scan after.
        assert_eq!(folder.scan().unwrap().paused_additions, 0);
    }

    pub(super) fn write_note(dir: &Path, name: &str, lines: &str) {
        std::fs::write(
            dir.join(name),
            format!("---\ntitle: {name}\n{lines}---\nbody\n"),
        )
        .unwrap();
    }

    fn set_folder_setting(folder: &Folder, setting: &str, value: &str) {
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                &format!(
                    "UPDATE items SET properties = json_set(properties, '$.{setting}', ?1) WHERE id = ?2"
                ),
                [value, folder.folder.as_str()],
            )
            .unwrap();
    }

    #[test]
    fn a_folder_that_holds_new_files_outside_its_query_keeps_them_unsent_and_unwritten() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_with(
            "01a00000-0000-7000-8000-00000000b001",
            serde_json::json!({ "query": { "state": ["active"] }, "outside_query": "hold" }),
            None,
        );
        write_note(dir.path(), "in.md", "");
        write_note(dir.path(), "out.md", "state: archived\n");
        let before = std::fs::read(dir.path().join("out.md")).unwrap();
        let scanned = folder.scan().unwrap();
        assert_eq!(
            (scanned.created, scanned.held_outside),
            (1, 1),
            "{scanned:?}"
        );
        assert_eq!(creates_queued(&folder), 1, "the held file was sent");
        assert_eq!(std::fs::read(dir.path().join("out.md")).unwrap(), before);
        assert_eq!(folder.scan().unwrap().held_outside, 1);

        landed(&folder, "in.md");
        let status = folder.status().unwrap();
        assert_eq!(status.paused.outside_query, 1);
        assert_eq!(status.paused.additions, 0);
        let held: Vec<_> = status
            .files
            .iter()
            .filter(|file| file.flag == Some("outside_query"))
            .map(|file| (file.path.as_str(), file.status, file.item_id.clone()))
            .collect();
        assert_eq!(held, [("out.md", "held", None)]);
        let listed = folder.unmatched_files().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(
            (listed[0].path.as_str(), listed[0].item_id.is_none()),
            ("out.md", true)
        );
        assert!(listed[0].held.is_some() && listed[0].kept.is_none());
        let removed = folder.remove_unmatched(&["out.md".into()]).unwrap();
        assert!(removed.removed.is_empty(), "{removed:?}");
        assert!(dir.path().join("out.md").is_file());

        write_note(dir.path(), "out.md", "state: active\n");
        let edited = folder.scan().unwrap();
        assert_eq!((edited.created, edited.held_outside), (1, 0), "{edited:?}");
        assert!(folder.unmatched_files().unwrap().is_empty());
        assert_eq!(folder.status().unwrap().paused.outside_query, 0);
    }

    #[test]
    fn a_folder_sends_a_new_file_outside_its_query_unless_it_holds_it() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_with(
            "01a00000-0000-7000-8000-00000000b002",
            serde_json::json!({ "query": { "state": ["active"] } }),
            None,
        );
        write_note(dir.path(), "out.md", "state: archived\n");
        let sent = folder.scan().unwrap();
        assert_eq!((sent.created, sent.held_outside), (1, 0), "{sent:?}");

        let (dir, folder) = folder_with(
            "01a00000-0000-7000-8000-00000000b003",
            serde_json::json!({ "query": { "state": ["active"] }, "outside_query": "hold" }),
            None,
        );
        write_note(dir.path(), "out.md", "state: archived\n");
        assert_eq!(folder.scan().unwrap().held_outside, 1);
        set_folder_setting(&folder, "outside_query", "send");
        let released = folder.scan().unwrap();
        assert_eq!(
            (released.created, released.held_outside),
            (1, 0),
            "{released:?}"
        );
        assert!(
            state::held_outside(&folder.core.conn().unwrap())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_new_file_is_judged_by_type_tier_and_filter_as_well_as_state() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_with(
            "01a00000-0000-7000-8000-00000000b004",
            serde_json::json!({
                "query": { "types": ["core.note"], "filter": "properties.title neq \"out.md\"" },
                "outside_query": "hold",
            }),
            None,
        );
        write_note(dir.path(), "in.md", "");
        write_note(dir.path(), "out.md", "");
        write_note(dir.path(), "feed.md", "tier: feed\n");
        write_note(dir.path(), "bookmark.md", "type: core.bookmark\n");
        let scanned = folder.scan().unwrap();
        assert_eq!(
            (scanned.created, scanned.held_outside),
            (1, 3),
            "{scanned:?}"
        );
        assert_eq!(
            state::held_outside(&folder.core.conn().unwrap()).unwrap(),
            ["bookmark.md", "feed.md", "out.md"]
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_new_file_the_dry_run_cannot_judge_is_neither_sent_nor_reported_held() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_with(
            "01a00000-0000-7000-8000-00000000b010",
            serde_json::json!({ "query": { "state": ["active"] }, "outside_query": "hold" }),
            None,
        );
        write_note(dir.path(), "in.md", "");
        write_note(dir.path(), "out.md", "state: archived\n");
        {
            let _failing = crate::fault::fail_on_this_thread("folder-outside-dry-run");
            let scanned = folder.scan().unwrap();
            assert_eq!(
                (scanned.created, scanned.held_outside),
                (0, 0),
                "{scanned:?}"
            );
            assert_eq!(creates_queued(&folder), 0, "a file was sent unjudged");
            assert!(
                state::held_outside(&folder.core.conn().unwrap())
                    .unwrap()
                    .is_empty()
            );
            assert!(
                state::bound_at(&folder.core.conn().unwrap(), "in.md")
                    .unwrap()
                    .is_none()
            );
        }
        let scanned = folder.scan().unwrap();
        assert_eq!(
            (scanned.created, scanned.held_outside),
            (1, 1),
            "{scanned:?}"
        );
    }

    #[test]
    fn a_new_file_is_judged_beneath_with_the_folders_default_edges() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_beside_shelves(serde_json::json!({
            "query": { "beneath": SHELF },
            "outside_query": "hold",
            "defaults": { "edges": { "parent-of": [SHELF] } },
        }));
        write_note(dir.path(), "in.md", "");
        let sent = folder.scan().unwrap();
        assert_eq!((sent.created, sent.held_outside), (1, 0), "{sent:?}");

        let (dir, folder) = folder_beside_shelves(serde_json::json!({
            "query": { "beneath": SHELF },
            "outside_query": "hold",
        }));
        write_note(dir.path(), "out.md", "");
        let held = folder.scan().unwrap();
        assert_eq!((held.created, held.held_outside), (0, 1), "{held:?}");
    }

    #[test]
    fn a_new_document_is_judged_beneath_with_the_edge_lines_it_writes() {
        let (_, _registry) = registry::tests::own_registry();
        let settings = || {
            serde_json::json!({
                "query": { "beneath": SHELF },
                "outside_query": "hold",
            })
        };
        let other = "01a00000-0000-7000-8000-0000000000b3";
        for (mode, line, created, held) in [
            ("send", format!("child-of: \"[[{SHELF}]]\"\n"), 1, 0),
            ("hold", format!("child-of: \"[[{SHELF}]]\"\n"), 1, 0),
            ("hold", format!("child-of: \"[[{other}]]\"\n"), 0, 1),
            (
                "hold",
                "child-of: \"[[nothing here by this name]]\"\n".into(),
                0,
                1,
            ),
            ("hold", String::new(), 0, 1),
        ] {
            let mut settings = settings();
            settings["outside_query"] = mode.into();
            let (dir, folder) = folder_beside_shelves(settings);
            crate::store::upsert_item(
                &folder.core.conn().unwrap(),
                &crate::store::testing::wire_item(
                    other,
                    "core.collection",
                    "active",
                    "2026-01-01T00:00:00Z",
                    serde_json::json!({ "title": other }),
                ),
                None,
                &Default::default(),
            )
            .unwrap();
            write_note(dir.path(), "own.md", &line);
            let scanned = folder.scan().unwrap();
            assert_eq!(
                (scanned.created, scanned.held_outside),
                (created, held),
                "{mode} {line:?}: {scanned:?}"
            );
        }
    }

    #[test]
    fn a_new_file_is_judged_by_the_properties_its_bytes_give_it() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_with(
            "01a00000-0000-7000-8000-00000000b011",
            serde_json::json!({
                "query": { "filter": "properties.mime_type eq \"image/png\"" },
                "outside_query": "hold",
            }),
            None,
        );
        std::fs::write(dir.path().join("a.png"), [0x89_u8, 0x50, 0x4e, 0x47]).unwrap();
        std::fs::write(dir.path().join("b.jpg"), [0xff_u8, 0xd8, 0xff]).unwrap();
        let scanned = folder.scan().unwrap();
        assert_eq!(
            (scanned.created, scanned.held_outside),
            (1, 1),
            "{scanned:?}"
        );
        assert_eq!(
            state::held_outside(&folder.core.conn().unwrap()).unwrap(),
            ["b.jpg"]
        );
    }

    #[test]
    fn files_held_outside_the_query_do_not_count_toward_the_addition_threshold() {
        let (_, _registry) = registry::tests::own_registry();
        for (id, mode, held, paused) in [
            ("01a00000-0000-7000-8000-00000000b005", "hold", 3, 0),
            ("01a00000-0000-7000-8000-00000000b006", "send", 0, 4),
        ] {
            let (dir, folder) = folder_with(
                id,
                serde_json::json!({
                    "query": { "state": ["active"] },
                    "outside_query": mode,
                    "addition_threshold": { "files": 1, "fraction": 0.0 },
                }),
                None,
            );
            write_note(dir.path(), "first.md", "");
            assert_eq!(folder.scan().unwrap().created, 1);
            for name in ["a.md", "b.md", "c.md"] {
                write_note(dir.path(), name, "state: archived\n");
            }
            write_note(dir.path(), "d.md", "");
            let scanned = folder.scan().unwrap();
            assert_eq!(
                (scanned.held_outside, scanned.paused_additions),
                (held, paused),
                "{mode}: {scanned:?}"
            );
            assert_eq!(scanned.created, usize::from(mode == "hold"), "{mode}");
        }
    }

    #[test]
    fn a_drop_at_the_threshold_is_sent_and_one_past_it_is_held() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_past_its_first_scan(
            "01a00000-0000-7000-8000-00000000a002",
            serde_json::json!({ "files": 3, "fraction": 0.0 }),
        );
        drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
        let sent = folder.scan().unwrap();
        assert_eq!((sent.created, sent.paused_additions), (3, 0), "{sent:?}");
        let (dir, folder) = folder_past_its_first_scan(
            "01a00000-0000-7000-8000-00000000a003",
            serde_json::json!({ "files": 3, "fraction": 0.0 }),
        );
        drop_notes(dir.path(), &["a.md", "b.md", "c.md", "d.md"]);
        let held = folder.scan().unwrap();
        assert_eq!((held.created, held.paused_additions), (0, 4), "{held:?}");
    }

    #[test]
    fn a_hold_clears_by_itself_when_the_files_are_deleted_or_the_threshold_is_met() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_past_its_first_scan(
            "01a00000-0000-7000-8000-00000000a004",
            serde_json::json!({ "files": 2, "fraction": 0.0 }),
        );
        drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
        assert_eq!(folder.scan().unwrap().paused_additions, 3);
        std::fs::remove_file(dir.path().join("c.md")).unwrap();
        let cleared = folder.scan().unwrap();
        assert_eq!(
            (cleared.created, cleared.paused_additions),
            (2, 0),
            "{cleared:?}"
        );
        assert!(
            state::paused_additions(&folder.core.conn().unwrap())
                .unwrap()
                .is_empty()
        );
    }

    /// Moves what the folder sent back by `minutes`, as that long passing
    /// would.
    fn minutes_pass(folder: &Folder, minutes: i64) {
        let conn = folder.core.conn().unwrap();
        let aged: Vec<(i64, usize)> = state::additions_sent(&conn)
            .unwrap()
            .into_iter()
            .map(|(minute, count)| (minute - minutes, count))
            .collect();
        state::set_additions_sent(&conn, &aged).unwrap();
    }

    #[test]
    fn a_drop_that_arrives_across_scans_is_held_once_the_window_passes_the_threshold() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_past_its_first_scan(
            "01a00000-0000-7000-8000-00000000a005",
            serde_json::json!({ "files": 4, "fraction": 0.0 }),
        );
        drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
        assert_eq!(folder.scan().unwrap().created, 3);
        minutes_pass(&folder, 2);
        drop_notes(dir.path(), &["d.md", "e.md"]);
        let held = folder.scan().unwrap();
        assert_eq!((held.created, held.paused_additions), (0, 2), "{held:?}");
        // A pass that holds them again writes nothing to the record.
        let digest = state::record_digest(&folder.core.conn().unwrap()).unwrap();
        folder.scan().unwrap();
        assert_eq!(
            state::record_digest(&folder.core.conn().unwrap()).unwrap(),
            digest
        );
    }

    #[test]
    fn a_pause_outlasts_the_window_and_waits_for_the_person() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_past_its_first_scan(
            "01a00000-0000-7000-8000-00000000a010",
            serde_json::json!({ "files": 4, "fraction": 0.0 }),
        );
        landed(&folder, "first.md");
        folder.pull().unwrap();
        drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
        assert_eq!(folder.scan().unwrap().created, 3);
        minutes_pass(&folder, 2);
        drop_notes(dir.path(), &["d.md", "e.md"]);
        assert_eq!(folder.scan().unwrap().paused_additions, 2);
        // Long after the window has emptied, the two are still held.
        minutes_pass(&folder, 20);
        let later = folder.scan().unwrap();
        assert_eq!((later.created, later.paused_additions), (0, 2), "{later:?}");
        let confirmed = folder.confirm().unwrap();
        assert_eq!(confirmed.added, 2, "{confirmed:?}");
        assert_eq!(folder.scan().unwrap().paused_additions, 0);
    }

    #[test]
    fn a_file_that_arrives_during_a_pause_is_held_with_it() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_past_its_first_scan(
            "01a00000-0000-7000-8000-00000000a011",
            serde_json::json!({ "files": 4, "fraction": 0.0 }),
        );
        drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
        assert_eq!(folder.scan().unwrap().created, 3);
        minutes_pass(&folder, 2);
        drop_notes(dir.path(), &["d.md", "e.md"]);
        assert_eq!(folder.scan().unwrap().paused_additions, 2);
        minutes_pass(&folder, 20);
        // One file alone is far under the threshold, and is held all the same.
        drop_notes(dir.path(), &["f.md"]);
        let joined = folder.scan().unwrap();
        assert_eq!(
            (joined.created, joined.paused_additions),
            (0, 3),
            "{joined:?}"
        );
    }

    #[test]
    fn a_new_file_saved_as_the_paused_files_are_deleted_is_not_held() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_past_its_first_scan(
            "01a00000-0000-7000-8000-00000000a021",
            serde_json::json!({ "files": 4, "fraction": 0.0 }),
        );
        drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
        assert_eq!(folder.scan().unwrap().created, 3);
        minutes_pass(&folder, 2);
        drop_notes(dir.path(), &["d.md", "e.md"]);
        assert_eq!(folder.scan().unwrap().paused_additions, 2);
        minutes_pass(&folder, 20);
        for name in ["d.md", "e.md"] {
            std::fs::remove_file(dir.path().join(name)).unwrap();
        }
        drop_notes(dir.path(), &["f.md"]);
        let sent = folder.scan().unwrap();
        assert_eq!((sent.created, sent.paused_additions), (1, 0), "{sent:?}");
        let conn = folder.core.conn().unwrap();
        assert!(state::paused_additions(&conn).unwrap().is_empty());
        assert_eq!(state::paused_base(&conn).unwrap(), 0);
    }

    #[test]
    fn a_window_ignores_minutes_after_the_clock_went_back() {
        let mut sent = vec![(105, 7), (1_105, 4)];
        assert_eq!(state::within_window(&mut sent, 110 * 60_000), 7);
        assert_eq!(sent, [(105, 7)]);
    }

    #[test]
    fn deleting_every_paused_file_clears_the_pause() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_past_its_first_scan(
            "01a00000-0000-7000-8000-00000000a012",
            serde_json::json!({ "files": 4, "fraction": 0.0 }),
        );
        drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
        assert_eq!(folder.scan().unwrap().created, 3);
        minutes_pass(&folder, 2);
        drop_notes(dir.path(), &["d.md", "e.md"]);
        assert_eq!(folder.scan().unwrap().paused_additions, 2);
        minutes_pass(&folder, 20);
        for name in ["d.md", "e.md"] {
            std::fs::remove_file(dir.path().join(name)).unwrap();
        }
        let cleared = folder.scan().unwrap();
        assert_eq!((cleared.created, cleared.paused_additions), (0, 0));
        assert!(
            state::paused_additions(&folder.core.conn().unwrap())
                .unwrap()
                .is_empty()
        );
        // The witness: a file now is judged on its own and sent.
        drop_notes(dir.path(), &["g.md"]);
        assert_eq!(folder.scan().unwrap().created, 1);
    }

    #[test]
    fn a_scan_with_no_new_file_between_two_bursts_does_not_end_the_drop() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_past_its_first_scan(
            "01a00000-0000-7000-8000-00000000a00d",
            serde_json::json!({ "files": 4, "fraction": 0.0 }),
        );
        drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
        assert_eq!(folder.scan().unwrap().created, 3);
        // An edit's scan, which takes in nothing, and a few minutes.
        std::fs::write(dir.path().join("first.md"), "first, edited\n").unwrap();
        folder.scan().unwrap();
        minutes_pass(&folder, 3);
        folder.scan().unwrap();
        drop_notes(dir.path(), &["d.md", "e.md", "f.md"]);
        let held = folder.scan().unwrap();
        assert_eq!((held.created, held.paused_additions), (0, 3), "{held:?}");
    }

    #[test]
    fn two_small_drops_more_than_ten_minutes_apart_are_not_one() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_past_its_first_scan(
            "01a00000-0000-7000-8000-00000000a006",
            serde_json::json!({ "files": 4, "fraction": 0.0 }),
        );
        drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
        assert_eq!(folder.scan().unwrap().created, 3);
        minutes_pass(&folder, 11);
        drop_notes(dir.path(), &["d.md", "e.md", "f.md"]);
        let sent = folder.scan().unwrap();
        assert_eq!((sent.created, sent.paused_additions), (3, 0), "{sent:?}");
    }

    #[test]
    fn a_note_saved_every_few_minutes_is_never_held() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_past_its_first_scan(
            "01a00000-0000-7000-8000-00000000a00e",
            serde_json::json!({ "files": 3, "fraction": 0.0 }),
        );
        for n in 0..70 {
            drop_notes(dir.path(), &[&format!("note-{n}.md")]);
            let scanned = folder.scan().unwrap();
            assert_eq!(
                (scanned.created, scanned.paused_additions),
                (1, 0),
                "note {n}: {scanned:?}"
            );
            minutes_pass(&folder, 4);
        }
    }

    #[test]
    fn a_window_keeps_only_the_last_ten_minutes_and_a_record_that_is_small() {
        let mut sent = vec![(100, 5), (105, 7), (109, 1)];
        // A minute counts until its last second is ten minutes old.
        assert_eq!(state::within_window(&mut sent, 111 * 60_000 - 1), 13);
        assert_eq!(state::within_window(&mut sent, 111 * 60_000), 8);
        assert_eq!(sent, [(105, 7), (109, 1)]);
        state::record_sent(&mut sent, 109 * 60_000 + 59_000, 2);
        assert_eq!(sent, [(105, 7), (109, 3)]);
        assert_eq!(state::within_window(&mut sent, 120 * 60_000), 0);
        assert!(sent.is_empty());
    }

    #[test]
    fn a_folder_with_no_bound_files_is_judged_by_the_count_alone() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_with(
            "01a00000-0000-7000-8000-00000000a007",
            serde_json::json!({ "query": {}, "addition_threshold": { "files": 2 } }),
            None,
        );
        // Past its first sync, with nothing in it.
        state::gate_additions(&folder.core.conn().unwrap()).unwrap();
        drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
        let held = folder.scan().unwrap();
        assert_eq!((held.created, held.paused_additions), (0, 3), "{held:?}");
    }

    #[test]
    fn the_first_scan_takes_what_the_directory_holds_whatever_its_size() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_with(
            "01a00000-0000-7000-8000-00000000a008",
            serde_json::json!({ "query": {}, "addition_threshold": { "files": 1, "fraction": 0.0 } }),
            None,
        );
        drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
        let first = folder.scan().unwrap();
        assert_eq!((first.created, first.paused_additions), (3, 0), "{first:?}");
        // The witness: the next drop of the same size is held.
        drop_notes(dir.path(), &["d.md", "e.md", "f.md"]);
        assert_eq!(folder.scan().unwrap().paused_additions, 3);
    }

    #[test]
    fn a_waiting_first_sync_is_not_counted_by_the_addition_threshold() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_with(
            "01a00000-0000-7000-8000-00000000a009",
            serde_json::json!({ "query": {}, "addition_threshold": { "files": 1, "fraction": 0.0 } }),
            None,
        );
        folder.wait_for_confirmation().unwrap();
        drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
        let planned = folder.scan().unwrap();
        assert_eq!(
            (planned.created, planned.paused_additions),
            (3, 0),
            "{planned:?}"
        );
        assert!(
            !state::additions_gated(&folder.core.conn().unwrap()).unwrap()
                || state::bound_count(&folder.core.conn().unwrap()).unwrap() > 0
        );
    }

    #[test]
    fn edits_and_renames_of_bound_files_still_go_while_new_files_are_held() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_past_its_first_scan(
            "01a00000-0000-7000-8000-00000000a00a",
            serde_json::json!({ "files": 2, "fraction": 0.0 }),
        );
        landed(&folder, "first.md");
        drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
        std::fs::write(dir.path().join("first.md"), "first, edited\n").unwrap();
        let held = folder.scan().unwrap();
        assert_eq!(held.paused_additions, 3);
        assert_eq!(held.updated, 1, "{held:?}");
    }

    #[test]
    fn a_push_told_to_pass_additions_sends_a_large_drop() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_past_its_first_scan(
            "01a00000-0000-7000-8000-00000000a00b",
            serde_json::json!({ "files": 2, "fraction": 0.0 }),
        );
        drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
        let digest = state::record_digest(&folder.core.conn().unwrap()).unwrap();
        folder.allow_additions().unwrap();
        assert_eq!(
            state::record_digest(&folder.core.conn().unwrap()).unwrap(),
            digest,
            "the permission was stored, where a scan that never ran would leave it for a later one"
        );
        let sent = folder.scan().unwrap();
        assert_eq!((sent.created, sent.paused_additions), (3, 0), "{sent:?}");
        // It is for one scan.
        drop_notes(dir.path(), &["d.md", "e.md", "f.md"]);
        assert_eq!(folder.scan().unwrap().paused_additions, 3);
    }

    #[test]
    fn a_confirm_reports_the_held_files_it_let_go_of_and_not_those_deleted_since() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_past_its_first_scan(
            "01a00000-0000-7000-8000-00000000a00f",
            serde_json::json!({ "files": 2, "fraction": 0.0 }),
        );
        landed(&folder, "first.md");
        folder.pull().unwrap();
        drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
        assert_eq!(folder.scan().unwrap().paused_additions, 3);
        std::fs::remove_file(dir.path().join("c.md")).unwrap();
        let confirmed = folder.confirm().unwrap();
        assert_eq!(confirmed.added, 2, "{confirmed:?}");
    }

    #[test]
    fn a_confirmed_drop_does_not_let_through_files_that_arrived_after_the_pause() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_past_its_first_scan(
            "01a00000-0000-7000-8000-00000000a00c",
            serde_json::json!({ "files": 2, "fraction": 0.0 }),
        );
        landed(&folder, "first.md");
        folder.pull().unwrap();
        drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
        assert_eq!(folder.scan().unwrap().paused_additions, 3);
        drop_notes(dir.path(), &["d.md", "e.md", "f.md"]);
        let confirmed = folder.confirm().unwrap();
        assert_eq!(confirmed.added, 3, "{confirmed:?}");
        // The three held went; the three that came after are held now.
        assert_eq!(
            state::paused_additions(&folder.core.conn().unwrap()).unwrap(),
            ["d.md", "e.md", "f.md"]
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_sweep_queues_the_delete_of_an_item_nothing_changed_while_it_decides() {
        let (_, _registry) = registry::tests::own_registry();
        // The witness: the same hold with nothing changed in it sends the delete.
        let (_, folder, id, swept) =
            sweep_while_changed("01a00000-0000-7000-8000-0000000000c5", |_, _| {});
        assert_eq!(deletes_queued(&folder), [Some(1)], "{swept:?}");
        assert_eq!(swept.trashed, ["note.md"], "{swept:?} {id}");
    }

    #[test]
    fn a_sweep_with_no_server_trashes_a_file_item_whose_bytes_it_no_longer_holds() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_with(
            "01a00000-0000-7000-8000-0000000000c3",
            serde_json::json!({ "query": {} }),
            None,
        );
        for name in ["kept.bin", "changed.bin"] {
            std::fs::write(dir.path().join(name), name.as_bytes()).unwrap();
        }
        assert_eq!(folder.scan().unwrap().created, 2);
        let [unchanged, changed] = ["kept.bin", "changed.bin"].map(|name| landed(&folder, name));
        // As a pull leaves a file item it wrote: its bytes on the disk alone.
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                "DELETE FROM queue WHERE kind = ?1",
                [crate::model::WriteKind::UploadBlob.as_str()],
            )
            .unwrap();
        let catalog = crate::catalog::load(&folder.core.conn().unwrap()).unwrap();
        for id in [&unchanged, &changed] {
            let item = folder.core.get(id).unwrap().unwrap();
            let blob = bytes_of(&item, &catalog).unwrap();
            folder.core.let_go_blob(blob);
            assert!(folder.core.blob_file(blob).is_err(), "{blob} is still held");
        }
        for name in ["kept.bin", "changed.bin"] {
            std::fs::remove_file(dir.path().join(name)).unwrap();
        }
        assert_eq!(folder.scan().unwrap().missing, 2);
        // The witness: bytes changed elsewhere bring the file back.
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                "UPDATE items SET version = version + 1,
                   properties = json_set(properties, '$.blob_ref', ?2)
                 WHERE id = ?1",
                [&changed, &crate::blob::name_of(b"theirs")],
            )
            .unwrap();
        for name in ["kept.bin", "changed.bin"] {
            past_the_grace(&folder, name);
        }
        let swept = folder.scan().unwrap();
        assert_eq!(swept.trashed, ["kept.bin"], "{swept:?}");
        let deleted: Vec<_> = folder
            .core
            .queue()
            .unwrap()
            .into_iter()
            .filter(|write| write.kind == crate::model::WriteKind::DeleteItem)
            .filter_map(|write| write.item_id)
            .collect();
        assert_eq!(deleted, [unchanged]);
        assert_eq!(kept(&folder, "changed.bin"), None);
        assert!(
            state::bound_at(&folder.core.conn().unwrap(), "changed.bin")
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn a_sweep_trashes_every_linked_file_deleted_together_in_either_order() {
        // The sweep goes by path: the first case trashes the target before
        // the host that links to it is decided, the second the other way.
        for (n, (target, host)) in [("a.md", "b.md"), ("b.md", "a.md")].into_iter().enumerate() {
            let (_, _registry) = registry::tests::own_registry();
            let (dir, folder) = folder_with(
                &format!("01a00000-0000-7000-8000-0000000000d{n}"),
                serde_json::json!({ "query": {} }),
                None,
            );
            for name in [target, host] {
                std::fs::write(dir.path().join(name), format!("{name} words\n")).unwrap();
            }
            assert_eq!(folder.scan().unwrap().created, 2);
            let [to_id, host_id] = [target, host].map(|name| landed(&folder, name));
            // An edge the server holds, which the host's file shows as a line.
            folder
                .core
                .create_edge(&crate::model::EdgeDraft {
                    from_id: host_id.clone(),
                    to_id: to_id.clone(),
                    edge_type: "about".into(),
                    properties: Default::default(),
                    id: None,
                })
                .unwrap();
            folder
                .core
                .conn()
                .unwrap()
                .execute(
                    "DELETE FROM queue WHERE kind = ?1",
                    [crate::model::WriteKind::CreateEdge.as_str()],
                )
                .unwrap();
            folder.pull().unwrap();
            assert!(
                read(dir.path(), host).unwrap().contains("about:"),
                "{target}: the host's file does not show the link"
            );

            for name in [target, host] {
                std::fs::remove_file(dir.path().join(name)).unwrap();
            }
            assert_eq!(folder.scan().unwrap().missing, 2);
            for name in [target, host] {
                past_the_grace(&folder, name);
            }
            let swept = folder.scan().unwrap();
            let mut deleted: Vec<_> = folder
                .core
                .queue()
                .unwrap()
                .into_iter()
                .filter(|write| write.kind == crate::model::WriteKind::DeleteItem)
                .filter_map(|write| write.item_id)
                .collect();
            deleted.sort();
            let mut both = vec![to_id.clone(), host_id.clone()];
            both.sort();
            assert_eq!(deleted, both, "{target}: {swept:?}");
            assert_eq!(swept.deleted, 2, "{target}: {swept:?}");
            let pulled = folder.pull().unwrap();
            assert_eq!(pulled.revived, 0, "{target}: {pulled:?}");
            for name in [target, host] {
                assert!(
                    !dir.path().join(name).exists(),
                    "{target}: {name}, which the person deleted, came back"
                );
            }
        }
    }

    /// As if another device had changed the item's body to `body`.
    pub(super) fn changed_elsewhere(folder: &Folder, item_id: &str, body: &str) {
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                "UPDATE items SET version = version + 1,
                   properties = json_set(properties, '$.body', ?2)
                 WHERE id = ?1",
                [item_id, body],
            )
            .unwrap();
    }

    /// The files in the folder, its own state left out, with what each holds.
    fn files_in(dir: &Path) -> Vec<(String, String)> {
        let mut files: Vec<_> = walkdir(dir)
            .into_iter()
            .map(|path| {
                let text = std::fs::read_to_string(&path).unwrap();
                let name = path
                    .strip_prefix(dir)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                (name, text)
            })
            .collect();
        files.sort();
        files
    }

    fn walkdir(dir: &Path) -> Vec<std::path::PathBuf> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.file_name().is_some_and(|name| name == STATE_DIR) {
                continue;
            }
            if path.is_dir() {
                found.extend(walkdir(&path));
            } else {
                found.push(path);
            }
        }
        found
    }

    fn bound_paths(folder: &Folder) -> Vec<(String, String)> {
        state::every_bound(&folder.core.conn().unwrap())
            .unwrap()
            .into_iter()
            .map(|bound| (bound.path, bound.item_id))
            .collect()
    }

    #[test]
    fn a_pull_writes_back_no_file_moved_since_the_scan() {
        // Where the file goes, and the edit the person made in it as it went.
        for (to, edit) in [
            ("moved.md", None),
            ("sub/moved.md", None),
            ("moved.md", Some("mine")),
        ] {
            let (dir, folder) = settled_notes(&["a.md"]);
            let item_id = landed(&folder, "a.md");
            if let Some(parent) = Path::new(to).parent() {
                std::fs::create_dir_all(dir.path().join(parent)).unwrap();
            }
            std::fs::rename(dir.path().join("a.md"), dir.path().join(to)).unwrap();
            if let Some(edit) = edit {
                let text = read(dir.path(), to).unwrap().replace("body", edit);
                std::fs::write(dir.path().join(to), text).unwrap();
            }

            let pulled = folder.pull().unwrap();
            assert!(
                !dir.path().join("a.md").exists(),
                "{to} {edit:?}: the pull wrote back a file moved since the scan: {pulled:?}"
            );
            assert_eq!(pulled.written + pulled.rewritten, 0, "{to}: {pulled:?}");
            assert_eq!(pulled.unwritten, 1, "{to}: {pulled:?}");

            let scanned = folder.scan().unwrap();
            assert_eq!(
                (scanned.created, scanned.renamed, scanned.missing),
                (0, 1, 0),
                "{to}: {scanned:?}"
            );
            folder.pull().unwrap();
            folder.scan().unwrap();
            let files = files_in(dir.path());
            assert_eq!(files.len(), 1, "{to}: {files:?}");
            assert_eq!(files[0].0, to);
            assert!(files[0].1.contains(&format!("marfa_id: {item_id}")));
            assert_eq!(bound_paths(&folder), [(to.to_string(), item_id.clone())]);
            // The item followed the move: its title is the new name.
            let item = folder.core.get(&item_id).unwrap().unwrap();
            assert_eq!(item.properties["title"], "moved", "{to}");
            if let Some(edit) = edit {
                assert!(files[0].1.contains(edit), "{to}: {files:?}");
                assert!(body_of(&folder, to).starts_with(edit));
            }
        }
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    #[test]
    fn a_pull_ends_with_one_full_flush_however_many_files_it_lands() {
        let (dir, folder) = settled_notes(&["a.md", "b.md", "c.md"]);
        let mut counted = Vec::new();
        for (round, names) in [&["a.md"][..], &["a.md", "b.md", "c.md"]]
            .into_iter()
            .enumerate()
        {
            let body = format!("from elsewhere {round}");
            for name in names {
                changed_elsewhere(&folder, &landed(&folder, name), &body);
            }
            landing::COUNTS.with(|counts| counts.set((0, 0)));
            let pulled = folder.pull().unwrap();
            assert_eq!(pulled.rewritten, names.len(), "{pulled:?}");
            for name in names {
                assert!(read(dir.path(), name).unwrap().contains(&body));
            }
            counted.push(landing::COUNTS.with(std::cell::Cell::get));
        }
        // The first pull also writes the settings file, in full; the second
        // lands three files and ends with the one flush for them all.
        assert_eq!(counted[1].1, 1, "{counted:?}: a full flush a file");
        if cfg!(any(target_os = "macos", target_os = "ios")) {
            assert_eq!(
                counted[1].0,
                counted[0].0 + 4,
                "{counted:?}: two ordering flushes a file"
            );
        }
        // The witness: a pull that lands nothing flushes nothing.
        landing::COUNTS.with(|counts| counts.set((0, 0)));
        folder.pull().unwrap();
        assert_eq!(landing::COUNTS.with(std::cell::Cell::get), (0, 0));
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    #[test]
    fn a_pull_that_errors_part_way_still_flushes_the_files_it_ordered() {
        let (_dir, folder) = settled_notes(&["a.md"]);
        folder
            .core
            .conn()
            .map(|conn| crate::store::meta_set(&conn, crate::store::META_REFILL, "{}"))
            .unwrap()
            .unwrap();
        let fails = |folder: &Folder| {
            landing::COUNTS.with(|counts| counts.set((0, 0)));
            let failed = folder.pull_into(None, &mut PullReport::default(), None);
            assert!(
                matches!(failed, Err(CoreError::HydrationIncomplete)),
                "{failed:?}"
            );
            landing::COUNTS.with(std::cell::Cell::get)
        };
        // The witness: with nothing ordered, the failed pull flushes nothing.
        assert_eq!(fails(&folder), (0, 0));
        folder
            .land_ordered(
                &folder.core.conn().unwrap(),
                &folder.root.join("b.md"),
                |file, _| std::io::Write::write_all(file, b"text"),
                |_| true,
            )
            .unwrap();
        assert_eq!(fails(&folder).1, 1, "the ordered file was left unflushed");
        assert_eq!(fails(&folder), (0, 0), "and it is flushed only once");
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    #[test]
    fn a_file_on_another_volume_than_the_store_lands_in_full() {
        use std::os::unix::fs::MetadataExt;
        let (dir, folder) = settled_notes(&["a.md"]);
        for name in ["same", "other"] {
            std::fs::create_dir(dir.path().join(name)).unwrap();
        }
        let other = std::fs::metadata(dir.path().join("other")).unwrap().ino();
        FOREIGN_VOLUME.with(|foreign| foreign.borrow_mut().push(other));
        let land = |path: &str| {
            landing::COUNTS.with(|counts| counts.set((0, 0)));
            folder
                .land_ordered(
                    &folder.core.conn().unwrap(),
                    &folder.root.join(path),
                    |file, _| std::io::Write::write_all(file, b"text"),
                    |_| true,
                )
                .unwrap();
            landing::COUNTS.with(std::cell::Cell::get)
        };
        let (same, elsewhere) = (land("same/a.md"), land("other/a.md"));
        FOREIGN_VOLUME.with(|foreign| foreign.borrow_mut().clear());
        assert_eq!(same, (2, 0), "the witness: one volume is ordered only");
        assert_eq!(elsewhere, (0, 2), "another volume is made durable in full");
        // Only the ordered landing waits for the closing flush.
        landing::COUNTS.with(|counts| counts.set((0, 0)));
        folder.flush_landed().unwrap();
        assert_eq!(landing::COUNTS.with(std::cell::Cell::get), (0, 1));
    }

    #[test]
    fn a_pull_writes_back_no_file_deleted_since_the_scan_and_the_delete_stands() {
        // A note the pull has written into, and one deleted before the
        // folder wrote its own lines into it.
        for written in [true, false] {
            let (dir, folder) = settled_notes(&["a.md"]);
            let item_id = landed(&folder, "a.md");
            if written {
                // Shown before the delete, so the item has moved on in
                // nothing the file shows once it is gone.
                changed_elsewhere(&folder, &item_id, "from b");
                folder.pull().unwrap();
                folder.scan().unwrap();
                assert!(read(dir.path(), "a.md").unwrap().contains("from b"));
            }
            std::fs::remove_file(dir.path().join("a.md")).unwrap();

            let pulled = folder.pull().unwrap();
            assert!(!dir.path().join("a.md").exists(), "{written}: {pulled:?}");
            assert_eq!(pulled.unwritten, 1, "{written}: {pulled:?}");

            assert_eq!(folder.scan().unwrap().missing, 1);
            let pulled = folder.pull().unwrap();
            assert_eq!(pulled.revived, 0, "{written}: {pulled:?}");
            assert!(!dir.path().join("a.md").exists(), "{written}");
            past_the_grace(&folder, "a.md");
            let swept = folder.scan().unwrap();
            assert_eq!(swept.deleted, 1, "{written}: {swept:?}");
            assert_eq!(swept.trashed, ["a.md"], "{written}");
            assert!(files_in(dir.path()).is_empty());
            folder.pull().unwrap();
            assert!(files_in(dir.path()).is_empty());
            assert!(bound_paths(&folder).is_empty(), "{written}");
        }
    }

    #[test]
    fn a_file_deleted_since_the_scan_comes_back_once_journaled_for_a_change_it_shows() {
        let (dir, folder) = settled_notes(&["a.md"]);
        let item_id = landed(&folder, "a.md");
        std::fs::remove_file(dir.path().join("a.md")).unwrap();
        changed_elsewhere(&folder, &item_id, "from b");

        let pulled = folder.pull().unwrap();
        assert!(!dir.path().join("a.md").exists(), "{pulled:?}");
        assert_eq!(pulled.unwritten, 1, "{pulled:?}");

        // The scan journals it, and the pull after revives it inside the grace.
        assert_eq!(folder.scan().unwrap().missing, 1);
        let revived = folder.pull().unwrap();
        assert_eq!(revived.revived, 1, "{revived:?}");
        let files = files_in(dir.path());
        assert_eq!(files.len(), 1, "{files:?}");
        assert!(files[0].1.contains("from b"));
        assert!(files[0].1.contains(&format!("marfa_id: {item_id}")));
        let scanned = folder.scan().unwrap();
        assert_eq!((scanned.created, scanned.missing), (0, 0), "{scanned:?}");
        assert!(
            state::journaled(&folder.core.conn().unwrap())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_file_the_pull_wrote_and_then_gone_since_the_scan_is_unwritten_not_unchanged() {
        // Kept in place, the witness; deleted; moved.
        for gone in [None, Some(None), Some(Some("moved.md"))] {
            let (dir, folder) = settled_notes(&["a.md"]);
            let item_id = landed(&folder, "a.md");
            std::fs::remove_file(dir.path().join("a.md")).unwrap();
            changed_elsewhere(&folder, &item_id, "from b");
            folder.pull().unwrap();
            assert_eq!(folder.scan().unwrap().missing, 1);
            // Revived, the file is all the pull's: no line in it was typed.
            assert_eq!(folder.pull().unwrap().revived, 1, "{gone:?}");
            folder.scan().unwrap();
            let revived = read(dir.path(), "a.md").unwrap();
            match gone {
                None => {}
                Some(None) => std::fs::remove_file(dir.path().join("a.md")).unwrap(),
                Some(Some(to)) => {
                    std::fs::rename(dir.path().join("a.md"), dir.path().join(to)).unwrap();
                }
            }

            let pulled = folder.pull().unwrap();
            assert_eq!(pulled.written + pulled.rewritten, 0, "{gone:?}: {pulled:?}");
            if gone.is_none() {
                assert_eq!((pulled.unchanged, pulled.unwritten), (1, 0), "{pulled:?}");
                assert!(pulled.flagged.is_empty(), "{pulled:?}");
                assert_eq!(read(dir.path(), "a.md"), Some(revived));
                continue;
            }
            assert_eq!(
                (pulled.unchanged, pulled.unwritten),
                (0, 1),
                "{gone:?}: {pulled:?}"
            );
            assert_eq!(pulled.flagged.len(), 1, "{pulled:?}");
            assert_eq!(
                (pulled.flagged[0].path.as_str(), pulled.flagged[0].flag),
                ("a.md", "unwritten")
            );
            assert!(!dir.path().join("a.md").exists(), "{gone:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_pull_writes_nothing_over_a_file_it_cannot_read() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, folder) = settled_notes(&["a.md"]);
        let item_id = landed(&folder, "a.md");
        changed_elsewhere(&folder, &item_id, "from b");
        let path = dir.path().join("a.md");
        let before = std::fs::read(&path).unwrap();
        let _sealed = crate::test_folders::locked(&path, 0o000);
        if std::fs::read(&path).is_ok() {
            // Run as a user every file is readable to.
            return;
        }

        let pulled = folder.pull().unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(pulled.unwritten, 1, "{pulled:?}");
        assert_eq!(pulled.written + pulled.rewritten, 0, "{pulled:?}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(bound_paths(&folder), [("a.md".to_string(), item_id)]);
        assert!(
            state::journaled(&folder.core.conn().unwrap())
                .unwrap()
                .is_empty()
        );
        // The witness: readable again, the same pull writes the change.
        folder.pull().unwrap();
        assert!(read(dir.path(), "a.md").unwrap().contains("from b"));
    }

    #[test]
    fn a_pull_writes_into_a_present_file_changed_elsewhere() {
        // The witness for the tests above: the same pull with the file in
        // place writes the change.
        let (dir, folder) = settled_notes(&["a.md"]);
        let item_id = landed(&folder, "a.md");
        changed_elsewhere(&folder, &item_id, "from b");
        let pulled = folder.pull().unwrap();
        assert_eq!(pulled.unwritten, 0, "{pulled:?}");
        assert!(read(dir.path(), "a.md").unwrap().contains("from b"));
    }

    const BINNED_SHELF: &str = "01a00000-0000-7000-8000-0000000000b1";
    const SHELF: &str = "01a00000-0000-7000-8000-0000000000b2";

    /// A folder whose copy holds the built-in catalog, a collection, `SHELF`,
    /// and one in the bin, `BINNED_SHELF`.
    fn folder_beside_shelves(settings: Value) -> (ScannedDir, Folder) {
        let (dir, folder) = scanned_folder_with(settings, Some(serde_json::json!([])));
        {
            let conn = folder.core.conn().unwrap();
            for (id, state) in [(BINNED_SHELF, "trashed"), (SHELF, "active")] {
                crate::store::upsert_item(
                    &conn,
                    &crate::store::testing::wire_item(
                        id,
                        "core.collection",
                        state,
                        "2026-01-01T00:00:00Z",
                        serde_json::json!({ "title": id }),
                    ),
                    None,
                    &Default::default(),
                )
                .unwrap();
            }
        }
        (dir, folder)
    }

    fn queued_kinds(folder: &Folder, kind: WriteKind) -> usize {
        folder
            .core
            .queue()
            .unwrap()
            .iter()
            .filter(|row| row.kind == kind)
            .count()
    }

    fn flagged_at<'a>(report: &'a ScanReport, path: &str, flag: &str) -> Vec<&'a str> {
        report
            .flagged
            .iter()
            .filter(|flagged| flagged.path == path && flagged.flag == flag)
            .map(|flagged| flagged.reason.as_str())
            .collect()
    }

    fn refused_at<'a>(report: &'a ScanReport, path: &str) -> Vec<&'a str> {
        report
            .flagged
            .iter()
            .filter(|flagged| flagged.path == path && flagged.flag == "refused")
            .map(|flagged| flagged.reason.as_str())
            .collect()
    }

    #[test]
    fn a_default_edge_the_copy_refuses_flags_the_file_and_its_item_is_made_once() {
        let (dir, folder) = folder_beside_shelves(serde_json::json!({
            "query": {},
            "defaults": { "edges": { "in-collection": [SHELF, BINNED_SHELF] } }
        }));
        std::fs::write(dir.path().join("a.md"), "a note\n").unwrap();
        std::fs::write(dir.path().join("archive.bin"), [0x80_u8, 0x81, 0x82]).unwrap();

        let report = folder.scan().unwrap();
        assert_eq!(report.created, 2, "{report:?}");
        for path in ["a.md", "archive.bin"] {
            let refused = flagged_at(&report, path, "default_edge_refused");
            assert_eq!(refused.len(), 1, "{path}: {report:?}");
            assert!(refused[0].contains("item_not_found"), "{refused:?}");
            assert!(refused_at(&report, path).is_empty(), "{report:?}");
            let bound = state::bound_at(&folder.core.conn().unwrap(), path)
                .unwrap()
                .unwrap_or_else(|| panic!("{path} is not bound"));
            assert!(folder.core.get(&bound.item_id).unwrap().is_some());
        }
        // The witness: the default the copy takes is queued for each file.
        assert_eq!(queued_kinds(&folder, WriteKind::CreateItem), 2);
        let shelved = folder
            .core
            .queue()
            .unwrap()
            .into_iter()
            .filter(|row| row.kind == WriteKind::CreateEdge && row.to_id.as_deref() == Some(SHELF))
            .count();
        assert_eq!(shelved, 2);

        std::fs::write(dir.path().join("b.md"), "another note\n").unwrap();
        let again = folder.scan().unwrap();
        assert_eq!(again.created, 1, "{again:?}");
        assert_eq!(queued_kinds(&folder, WriteKind::CreateItem), 3);
        assert_eq!(
            flagged_at(&again, "b.md", "default_edge_refused").len(),
            1,
            "{again:?}"
        );
        assert!(
            flagged_at(&again, "a.md", "default_edge_refused").is_empty(),
            "{again:?}"
        );
    }

    const FOLDER_ID: &str = "01a00000-0000-7000-8000-000000000001";

    fn default_refusals(folder: &Folder, path: &str) -> Vec<state::Refused> {
        state::bound_at(&folder.core.conn().unwrap(), path)
            .unwrap()
            .unwrap_or_else(|| panic!("{path} is not bound"))
            .writes
            .refused
            .into_iter()
            .filter(|refused| matches!(refused.change, state::Change::DefaultEdge { .. }))
            .collect()
    }

    fn status_of_file(folder: &Folder, path: &str) -> status::FileStatus {
        folder
            .status()
            .unwrap()
            .files
            .into_iter()
            .find(|file| file.path == path)
            .unwrap_or_else(|| panic!("no status for {path}"))
    }

    fn put_shelf(folder: &Folder, state: &str) {
        crate::store::upsert_item(
            &folder.core.conn().unwrap(),
            &crate::store::testing::wire_item(
                BINNED_SHELF,
                "core.collection",
                state,
                "2026-01-01T00:00:00Z",
                serde_json::json!({ "title": BINNED_SHELF }),
            ),
            None,
            &Default::default(),
        )
        .unwrap();
    }

    fn edges_to(folder: &Folder, target: &str) -> usize {
        folder
            .core
            .queue()
            .unwrap()
            .iter()
            .filter(|row| row.kind == WriteKind::CreateEdge && row.to_id.as_deref() == Some(target))
            .count()
    }

    #[test]
    fn a_default_edge_the_copy_refuses_stays_in_status_and_is_made_once_it_can_be() {
        let (dir, folder) = folder_beside_shelves(serde_json::json!({
            "query": {},
            "defaults": { "edges": { "in-collection": [BINNED_SHELF] } }
        }));
        std::fs::write(dir.path().join("a.md"), "a note\n").unwrap();
        std::fs::write(dir.path().join("archive.bin"), [0x80_u8, 0x81, 0x82]).unwrap();
        // A file that writes its own line is no blank, so it is refused nothing.
        std::fs::write(
            dir.path().join("own.md"),
            format!("---\nin-collection: \"[[{SHELF}]]\"\n---\nown\n"),
        )
        .unwrap();
        assert_eq!(folder.scan().unwrap().created, 3);

        let before: Vec<Vec<u8>> = ["a.md", "archive.bin"]
            .map(|path| std::fs::read(dir.path().join(path)).unwrap())
            .into();
        for _ in 0..2 {
            for path in ["a.md", "archive.bin"] {
                let refused = default_refusals(&folder, path);
                assert_eq!(refused.len(), 1, "{path}: {refused:?}");
                assert!(
                    refused[0].reason.contains("item_not_found")
                        && refused[0].reason.contains("in-collection")
                        && refused[0].reason.contains(BINNED_SHELF)
                        && refused[0].reason.contains(if path == "a.md" {
                            "write that line in the file"
                        } else {
                            "make that edge in an app"
                        }),
                    "{refused:?}"
                );
                assert!(
                    path == "a.md" || !refused[0].reason.contains("in the file"),
                    "a file item has no line to write: {refused:?}"
                );
                let status = status_of_file(&folder, path);
                assert_eq!(
                    status.flag,
                    Some("default_edge_refused"),
                    "{path}: {status:?}"
                );
                assert_eq!(status.reason.as_deref(), Some(refused[0].reason.as_str()));
            }
            // The witness: the file that wrote its own line holds nothing.
            assert!(default_refusals(&folder, "own.md").is_empty());
            assert_eq!(status_of_file(&folder, "own.md").flag, None);
            // Still binned, so the scan only judges it again.
            folder.scan().unwrap();
        }
        assert_eq!(edges_to(&folder, BINNED_SHELF), 0);

        // Restored, the edge is made with no change to either file.
        put_shelf(&folder, "active");
        folder.scan().unwrap();
        assert_eq!(edges_to(&folder, BINNED_SHELF), 2);
        for path in ["a.md", "archive.bin"] {
            assert!(default_refusals(&folder, path).is_empty(), "{path}");
            assert_eq!(status_of_file(&folder, path).flag, None, "{path}");
        }
        let after: Vec<Vec<u8>> = ["a.md", "archive.bin"]
            .map(|path| std::fs::read(dir.path().join(path)).unwrap())
            .into();
        assert_eq!(before, after);
        folder.scan().unwrap();
        assert_eq!(edges_to(&folder, BINNED_SHELF), 2);
    }

    #[test]
    fn a_default_edge_refused_by_the_server_is_sent_again_only_after_the_file_changes() {
        let (dir, folder) = folder_beside_shelves(serde_json::json!({
            "query": {},
            "defaults": { "edges": { "in-collection": [SHELF] } }
        }));
        std::fs::write(dir.path().join("a.md"), "a note\n").unwrap();
        folder.scan().unwrap();
        assert_eq!(edges_to(&folder, SHELF), 1);
        let refuse = |folder: &Folder| {
            let rows: Vec<_> = folder
                .core
                .queue()
                .unwrap()
                .into_iter()
                .filter(|row| row.kind == WriteKind::CreateEdge && row.verdict.is_none())
                .collect();
            for row in rows {
                crate::store::record_refusal(
                    &folder.core.conn().unwrap(),
                    &row,
                    "validation_error",
                    None,
                    false,
                )
                .unwrap();
            }
            folder.hold_refused().unwrap();
        };
        refuse(&folder);
        let held = default_refusals(&folder, "a.md");
        assert_eq!(held.len(), 1, "{held:?}");
        assert!(held[0].reason.contains("validation_error"), "{held:?}");
        assert_eq!(
            status_of_file(&folder, "a.md").flag,
            Some("default_edge_refused")
        );
        // Its bytes are the file's own: a pull is not kept from them.
        let bound = state::bound_at(&folder.core.conn().unwrap(), "a.md")
            .unwrap()
            .unwrap();
        assert!(!bound.holds_refusal());

        // Nothing changed: the same refusal is not sent again.
        for _ in 0..3 {
            folder.scan().unwrap();
        }
        assert_eq!(edges_to(&folder, SHELF), 1);
        assert_eq!(default_refusals(&folder, "a.md").len(), 1);

        // Edited, it is sent once more, and held again if refused again.
        std::fs::write(dir.path().join("a.md"), "a note, edited\n").unwrap();
        folder.scan().unwrap();
        assert_eq!(edges_to(&folder, SHELF), 2);
        assert!(default_refusals(&folder, "a.md").is_empty());
        refuse(&folder);
        assert_eq!(default_refusals(&folder, "a.md").len(), 1);
        folder.scan().unwrap();
        folder.scan().unwrap();
        assert_eq!(edges_to(&folder, SHELF), 2);
    }

    fn hold_for(
        folder: &Folder,
        id: &str,
        by: crate::store::Removing,
    ) -> crate::store::HeldRemoving {
        let conn = folder.core.conn().unwrap();
        folder
            .core
            .hold_removing(&conn, vec![id.to_string()], by)
            .unwrap()
    }

    fn queued_between(folder: &Folder, from: &str, to: &str) -> usize {
        folder
            .core
            .queue()
            .unwrap()
            .iter()
            .filter(|row| {
                row.kind == WriteKind::CreateEdge
                    && row.item_id.as_deref() == Some(from)
                    && row.to_id.as_deref() == Some(to)
            })
            .count()
    }

    #[test]
    fn a_new_file_whose_default_parent_a_removal_holds_is_one_item_and_gets_its_edge_after() {
        use crate::store::Removing;
        for (parent, by) in [
            (BINNED_SHELF, Removing::Purge),
            (SHELF, Removing::Trash),
            (SHELF, Removing::Purge),
        ] {
            let (dir, folder) = folder_beside_shelves(serde_json::json!({
                "query": {},
                "defaults": { "edges": { "parent-of": [parent] } }
            }));
            let paths = ["a.md", "archive.bin"];
            std::fs::write(dir.path().join("a.md"), "a note\n").unwrap();
            std::fs::write(dir.path().join("archive.bin"), [0x80_u8, 0x81, 0x82]).unwrap();

            let held = hold_for(&folder, parent, by);
            for pass in 0..3 {
                let report = folder
                    .scan()
                    .unwrap_or_else(|error| panic!("{parent} {by:?} {pass}: {error}"));
                assert_eq!(report.created, if pass == 0 { 2 } else { 0 }, "{report:?}");
                assert_eq!(queued_kinds(&folder, WriteKind::CreateItem), 2, "{pass}");
                for path in paths {
                    let refused = default_refusals(&folder, path);
                    assert_eq!(refused.len(), 1, "{path}");
                    assert!(
                        refused[0].reason.contains("item_being_removed"),
                        "{refused:?}"
                    );
                    assert_eq!(
                        status_of_file(&folder, path).flag,
                        Some("default_edge_refused")
                    );
                    assert_eq!(
                        queued_between(&folder, parent, &item_of(&folder, path)),
                        0,
                        "{path}"
                    );
                }
            }

            drop(held);
            if parent == BINNED_SHELF {
                // The purge was refused and the shelf restored.
                put_shelf(&folder, "active");
            }
            for _ in 0..2 {
                assert_eq!(folder.scan().unwrap().created, 0);
                assert_eq!(queued_kinds(&folder, WriteKind::CreateItem), 2);
                for path in paths {
                    assert!(default_refusals(&folder, path).is_empty(), "{path}");
                    assert_eq!(status_of_file(&folder, path).flag, None, "{path}");
                    assert_eq!(
                        queued_between(&folder, parent, &item_of(&folder, path)),
                        1,
                        "{path}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_new_file_waits_while_a_trash_holds_every_item_and_is_then_one_item() {
        let (dir, folder) = folder_beside_shelves(serde_json::json!({
            "query": { "types": ["core.note", "core.file"], "state": ["active", "archived"] },
            "defaults": { "edges": { "parent-of": [SHELF] } }
        }));
        let paths = ["a.md", "archive.bin"];
        std::fs::write(
            dir.path().join("a.md"),
            "---\nstate: archived\n---\na note\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("archive.bin"), [0x80_u8, 0x81, 0x82]).unwrap();

        let held = hold_for(
            &folder,
            crate::store::EVERY_ITEM,
            crate::store::Removing::Trash,
        );
        for _ in 0..3 {
            let report = folder.scan().unwrap();
            assert_eq!(report.created, 0, "{report:?}");
            for path in paths {
                let waiting = flagged_at(&report, path, "waiting");
                assert_eq!(waiting.len(), 1, "{path}: {report:?}");
                assert!(waiting[0].contains("item_being_removed"), "{waiting:?}");
            }
            assert!(folder.core.queue().unwrap().is_empty());
        }

        drop(held);
        let report = folder.scan_watching(false, Duration::ZERO).unwrap();
        assert_eq!(report.created, 2, "{report:?}");
        assert_eq!(folder.scan().unwrap().created, 0);
        assert_eq!(queued_kinds(&folder, WriteKind::CreateItem), 2);
        assert_eq!(queued_kinds(&folder, WriteKind::TransitionItem), 1);
        for path in paths {
            let item = item_of(&folder, path);
            assert!(default_refusals(&folder, path).is_empty(), "{path}");
            assert_eq!(queued_between(&folder, SHELF, &item), 1, "{path}");
            assert_eq!(queued_between(&folder, &item, FOLDER_ID), 1, "{path}");
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_new_file_is_one_item_where_a_removal_holds_it_before_its_first_writes() {
        for (name, point, bytes, refusals) in [
            (
                "new.md",
                "folder-initial-archive:new.md",
                &b"---\nstate: archived\n---\nmy words\n"[..],
                3,
            ),
            (
                "new.bin",
                "folder-file-made:new.bin",
                &[0x80_u8, 0x81, 0x82][..],
                2,
            ),
        ] {
            let (dir, folder) = folder_beside_shelves(serde_json::json!({
                "query": {},
                "defaults": { "edges": { "in-collection": [SHELF] } }
            }));
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            let held = std::sync::Mutex::new(None);
            let first = scan_while_held(&folder, point, || {
                *held.lock().unwrap() = Some(hold_for(
                    &folder,
                    crate::store::EVERY_ITEM,
                    crate::store::Removing::Trash,
                ));
            })
            .unwrap();
            assert_eq!(first.created, 1, "{name}");
            let id = item_of(&folder, name);
            assert_eq!(folder.scan().unwrap().created, 0, "{name}");
            assert_eq!(queued_kinds(&folder, WriteKind::CreateEdge), 0, "{name}");
            let refused = state::bound_at(&folder.core.conn().unwrap(), name)
                .unwrap()
                .unwrap()
                .writes
                .refused;
            assert_eq!(refused.len(), refusals, "{name}: {refused:?}");
            assert!(
                refused
                    .iter()
                    .all(|refused| refused.reason.contains("item_being_removed")),
                "{name}: {refused:?}"
            );

            drop(held.into_inner().unwrap());
            for _ in 0..2 {
                assert_eq!(folder.scan().unwrap().created, 0, "{name}");
                assert_eq!(item_of(&folder, name), id);
                assert_eq!(queued_kinds(&folder, WriteKind::CreateItem), 1, "{name}");
                assert_eq!(queued_between(&folder, &id, SHELF), 1, "{name}");
                assert_eq!(queued_between(&folder, &id, FOLDER_ID), 1, "{name}");
                assert_eq!(queued_kinds(&folder, WriteKind::CreateEdge), 2, "{name}");
            }
            assert_eq!(std::fs::read(&path).unwrap(), bytes, "{name}");
        }
    }

    #[test]
    fn a_refused_default_edge_is_cleared_by_a_line_in_the_file_or_by_defaults_that_stop_naming_it()
    {
        let (dir, folder) = folder_beside_shelves(serde_json::json!({
            "query": {},
            "defaults": { "edges": { "in-collection": [BINNED_SHELF] } }
        }));
        for name in ["line.md", "settings.md"] {
            std::fs::write(dir.path().join(name), "a note\n").unwrap();
        }
        folder.scan().unwrap();
        for name in ["line.md", "settings.md"] {
            assert_eq!(default_refusals(&folder, name).len(), 1, "{name}");
        }

        // The person writes the line themselves.
        std::fs::write(
            dir.path().join("line.md"),
            format!("---\nin-collection: \"[[{SHELF}]]\"\n---\na note\n"),
        )
        .unwrap();
        folder.scan().unwrap();
        assert!(default_refusals(&folder, "line.md").is_empty());
        assert_eq!(default_refusals(&folder, "settings.md").len(), 1);

        // The defaults stop naming it.
        crate::store::upsert_item(
            &folder.core.conn().unwrap(),
            &crate::store::testing::wire_item(
                FOLDER_ID,
                "system.folder",
                "active",
                "2026-01-01T00:00:00Z",
                serde_json::json!({ "query": {}, "defaults": { "edges": { "in-collection": [SHELF] } } }),
            ),
            None,
            &Default::default(),
        )
        .unwrap();
        folder.scan().unwrap();
        assert!(default_refusals(&folder, "settings.md").is_empty());
        assert_eq!(status_of_file(&folder, "settings.md").flag, None);
        // The witness for both: nothing was made for the binned shelf.
        assert_eq!(edges_to(&folder, BINNED_SHELF), 0);
    }

    fn item_of(folder: &Folder, path: &str) -> String {
        state::bound_at(&folder.core.conn().unwrap(), path)
            .unwrap()
            .unwrap_or_else(|| panic!("{path} is not bound"))
            .item_id
    }

    #[test]
    fn a_default_edge_the_copy_already_holds_is_accepted_not_asked_for_twice() {
        let (dir, folder) = folder_beside_shelves(serde_json::json!({
            "query": {},
            "defaults": { "edges": { "in-collection": [BINNED_SHELF] } }
        }));
        std::fs::write(dir.path().join("a.md"), "a note\n").unwrap();
        std::fs::write(dir.path().join("archive.bin"), [0x80_u8, 0x81, 0x82]).unwrap();
        folder.scan().unwrap();
        for path in ["a.md", "archive.bin"] {
            assert_eq!(default_refusals(&folder, path).len(), 1, "{path}");
            let item = item_of(&folder, path);
            // The witness: an edge of that type to another item is not the
            // edge the default asks for.
            crate::store::put_server_edge(
                &folder.core.conn().unwrap(),
                &crate::store::testing::wire_edge(
                    &format!("other-{path}"),
                    &item,
                    SHELF,
                    "in-collection",
                ),
            )
            .unwrap();
            folder
                .settle_default_edges(&folder.settings().unwrap())
                .unwrap();
            assert_eq!(default_refusals(&folder, path).len(), 1, "{path}");
            // The person makes the edge in an app, and the pull brings it.
            crate::store::put_server_edge(
                &folder.core.conn().unwrap(),
                &crate::store::testing::wire_edge(
                    &format!("made-{path}"),
                    &item,
                    BINNED_SHELF,
                    "in-collection",
                ),
            )
            .unwrap();
        }
        // The witness is the restore test above: without the edge, this
        // restore queues one edge for each file.
        put_shelf(&folder, "active");
        folder.scan().unwrap();
        assert_eq!(edges_to(&folder, BINNED_SHELF), 0);
        for path in ["a.md", "archive.bin"] {
            assert!(default_refusals(&folder, path).is_empty(), "{path}");
            assert_eq!(status_of_file(&folder, path).flag, None, "{path}");
        }
    }

    #[test]
    fn a_refused_default_edge_is_cleared_when_its_item_is_in_the_bin_or_gone() {
        let (dir, folder) = folder_beside_shelves(serde_json::json!({
            "query": {},
            "defaults": { "edges": { "in-collection": [BINNED_SHELF] } }
        }));
        for name in ["kept.md", "binned.md", "gone.md"] {
            std::fs::write(dir.path().join(name), "a note\n").unwrap();
        }
        folder.scan().unwrap();
        for name in ["kept.md", "binned.md", "gone.md"] {
            assert_eq!(default_refusals(&folder, name).len(), 1, "{name}");
        }
        let binned = item_of(&folder, "binned.md");
        let gone = item_of(&folder, "gone.md");
        crate::store::upsert_item(
            &folder.core.conn().unwrap(),
            &crate::store::testing::wire_item(
                &binned,
                "core.note",
                "trashed",
                "2026-01-01T00:00:00Z",
                serde_json::json!({}),
            ),
            None,
            &Default::default(),
        )
        .unwrap();
        crate::store::purge_item(&folder.core.conn().unwrap(), &gone).unwrap();
        folder
            .settle_default_edges(&folder.settings().unwrap())
            .unwrap();
        assert!(default_refusals(&folder, "binned.md").is_empty());
        assert!(default_refusals(&folder, "gone.md").is_empty());
        // The witness: the item that is still there keeps its refusal.
        assert_eq!(default_refusals(&folder, "kept.md").len(), 1);
    }

    #[test]
    fn a_dead_edit_shows_as_dead_over_a_standing_default_refusal() {
        let (dir, folder) = folder_beside_shelves(serde_json::json!({
            "query": {},
            "defaults": { "edges": { "in-collection": [BINNED_SHELF] } }
        }));
        std::fs::write(dir.path().join("a.md"), "a note\n").unwrap();
        folder.scan().unwrap();
        let item = item_of(&folder, "a.md");
        assert_eq!(
            status_of_file(&folder, "a.md").flag,
            Some("default_edge_refused")
        );
        // The create has gone; an edit of the item has reached the limit.
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                "UPDATE queue SET verdict = 'accepted' WHERE kind = 'create_item'",
                [],
            )
            .unwrap();
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                "INSERT INTO queue (id,kind,item_id,idempotency_key,payload,sent,verdict,queued_at) VALUES ('edit','update_item',?1,'edit','{}',1,'dead','2026-01-01T00:00:00Z')",
                [&item],
            )
            .unwrap();
        let status = status_of_file(&folder, "a.md");
        assert_eq!(status.flag, Some("dead"), "{status:?}");
        assert!(default_refusals(&folder, "a.md").len() == 1);
    }

    #[test]
    fn a_refused_default_edge_does_not_keep_an_unmatched_file_from_removal() {
        let (dir, folder) = folder_beside_shelves(serde_json::json!({
            "query": { "types": ["core.note"] },
            "defaults": { "edges": { "in-collection": [BINNED_SHELF] } }
        }));
        std::fs::write(dir.path().join("a.md"), "a note\n").unwrap();
        folder.scan().unwrap();
        let mut bound = state::bound_at(&folder.core.conn().unwrap(), "a.md")
            .unwrap()
            .unwrap();
        assert_eq!(default_refusals(&folder, "a.md").len(), 1);
        // Left outside the query, with nothing waiting and the bytes as written.
        crate::store::upsert_item(
            &folder.core.conn().unwrap(),
            &crate::store::testing::wire_item(
                FOLDER_ID,
                "system.folder",
                "active",
                "2026-01-01T00:00:00Z",
                serde_json::json!({
                    "query": { "types": ["core.file.audio"] },
                    "defaults": { "edges": { "in-collection": [BINNED_SHELF] } }
                }),
            ),
            None,
            &Default::default(),
        )
        .unwrap();
        folder
            .core
            .conn()
            .unwrap()
            .execute("DELETE FROM queue", [])
            .unwrap();
        bound.writes.queued.clear();
        bound.written_hash = Some(state::hash(
            &std::fs::read(dir.path().join("a.md")).unwrap(),
        ));
        state::bind(&folder.core.conn().unwrap(), &bound).unwrap();
        state::set_unmatched(&folder.core.conn().unwrap(), &[bound.item_id.clone()]).unwrap();

        // The witness: a refused edit of the person's own keeps it.
        let mut own = bound.clone();
        own.writes.refused.push(state::Refused {
            change: state::Change::Edit,
            save: 1,
            reason: "validation_error".into(),
        });
        state::bind(&folder.core.conn().unwrap(), &own).unwrap();
        let kept = folder.unmatched_files().unwrap();
        assert!(
            kept[0]
                .kept
                .as_deref()
                .is_some_and(|why| why.contains("held or refused")),
            "{kept:?}"
        );

        state::bind(&folder.core.conn().unwrap(), &bound).unwrap();
        let free = folder.unmatched_files().unwrap();
        assert_eq!(free.len(), 1, "{free:?}");
        assert_eq!(free[0].kept, None, "{free:?}");
    }

    #[test]
    fn a_retype_the_copy_refuses_for_a_standing_edge_holds_the_file_and_the_scan_goes_on() {
        const NOTE: &str = "01a00000-0000-7000-8000-0000000000c1";
        let (dir, folder) = folder_beside_shelves(serde_json::json!({ "query": {} }));
        {
            let conn = folder.core.conn().unwrap();
            crate::store::put_server_item(
                &conn,
                &crate::store::testing::note(NOTE, "n", "", "2026-01-01T00:00:00Z"),
                None,
                &marfa_rules::catalog::Catalog::empty(),
            )
            .unwrap();
            crate::store::put_server_edge(
                &conn,
                &crate::store::testing::wire_edge("shelved", NOTE, SHELF, "in-collection"),
            )
            .unwrap();
        }
        let file = |r#type: &str| {
            format!("---\nmarfa_id: {NOTE}\nmarfa_version: 1\ntype: {type}\ntitle: n\n---\n")
        };
        std::fs::write(dir.path().join("n.md"), file("core.note")).unwrap();
        let first = folder.scan().unwrap();
        assert!(refused_at(&first, "n.md").is_empty(), "{first:?}");
        let updates = queued_kinds(&folder, WriteKind::UpdateItem);

        std::fs::write(dir.path().join("n.md"), file("core.collection")).unwrap();
        std::fs::write(dir.path().join("late.md"), "a later note\n").unwrap();
        let report = folder.scan().unwrap();
        let refused = refused_at(&report, "n.md");
        assert_eq!(refused.len(), 1, "{report:?}");
        assert!(
            refused[0].contains("edge_constraint_violation"),
            "{refused:?}"
        );
        assert_eq!(report.created, 1, "{report:?}");
        assert_eq!(queued_kinds(&folder, WriteKind::UpdateItem), updates);
        assert_eq!(folder.core.get(NOTE).unwrap().unwrap().r#type, "core.note");
        // Held, the file is asked again at the next scan, and refused again.
        let again = folder.scan().unwrap();
        assert_eq!(refused_at(&again, "n.md").len(), 1, "{again:?}");

        // The witness: a retype no standing edge refuses is queued.
        std::fs::write(dir.path().join("n.md"), file("core.task")).unwrap();
        let taken = folder.scan().unwrap();
        assert!(refused_at(&taken, "n.md").is_empty(), "{taken:?}");
        assert_eq!(queued_kinds(&folder, WriteKind::UpdateItem), updates + 1);
    }

    #[test]
    fn a_line_the_copy_refuses_keeps_the_edges_queued_before_it_and_is_held_by_its_line() {
        const OTHER: &str = "01a00000-0000-7000-8000-0000000000d1";
        let (dir, folder) = folder_beside_shelves(serde_json::json!({ "query": {} }));
        crate::store::put_server_item(
            &folder.core.conn().unwrap(),
            &crate::store::testing::note(OTHER, "other", "", "2026-01-01T00:00:00Z"),
            None,
            &marfa_rules::catalog::Catalog::empty(),
        )
        .unwrap();
        // `about` is read before `in-collection`, and a note is no container.
        std::fs::write(
            dir.path().join("a.md"),
            format!("---\nabout: \"[[{OTHER}]]\"\nin-collection: \"[[{OTHER}]]\"\n---\nbody\n"),
        )
        .unwrap();
        let report = folder.scan().unwrap();
        assert_eq!(report.created, 1, "{report:?}");
        let refused = refused_at(&report, "a.md");
        assert_eq!(refused.len(), 1, "{report:?}");
        assert!(
            refused[0].contains("edge_constraint_violation"),
            "{refused:?}"
        );

        let bound = state::bound_at(&folder.core.conn().unwrap(), "a.md")
            .unwrap()
            .unwrap();
        let about = folder
            .core
            .edges_from(&bound.item_id)
            .unwrap()
            .into_iter()
            .find(|edge| edge.edge_type == "about")
            .expect("the about edge is queued");
        let queue = folder.core.queue().unwrap();
        let about_write = queue
            .iter()
            .find(|row| {
                row.kind == WriteKind::CreateEdge && row.edge_id.as_deref() == Some(&about.id)
            })
            .expect("the about edge's write");
        assert!(
            bound
                .writes
                .queued
                .iter()
                .any(|queued| queued.id == about_write.id),
            "{bound:?}"
        );
        let shelved = state::Line {
            edge_type: "in-collection".into(),
            end: marfa_rules::catalog::End::From,
            other: OTHER.into(),
        };
        assert!(bound.lines.contains(&shelved), "{bound:?}");
        assert!(
            bound.writes.refused.iter().any(|refused| refused.change
                == state::Change::Edge {
                    line: shelved.clone(),
                    shown: true
                }),
            "{bound:?}"
        );

        // Unchanged, the file's line is judged again, refused again, and
        // queues nothing.
        let edges = queued_kinds(&folder, WriteKind::CreateEdge);
        let again = folder.scan().unwrap();
        assert_eq!(refused_at(&again, "a.md").len(), 1, "{again:?}");
        assert_eq!(queued_kinds(&folder, WriteKind::CreateEdge), edges);
        let bound = state::bound_at(&folder.core.conn().unwrap(), "a.md")
            .unwrap()
            .unwrap();
        assert_eq!(bound.writes.refused.len(), 1, "{bound:?}");

        // The line taken out, the file is held by it no longer.
        std::fs::write(
            dir.path().join("a.md"),
            format!("---\nabout: \"[[{OTHER}]]\"\n---\nbody\n"),
        )
        .unwrap();
        let cleared = folder.scan().unwrap();
        assert!(refused_at(&cleared, "a.md").is_empty(), "{cleared:?}");
        let bound = state::bound_at(&folder.core.conn().unwrap(), "a.md")
            .unwrap()
            .unwrap();
        assert!(bound.writes.refused.is_empty(), "{bound:?}");
    }

    #[test]
    fn a_line_the_copy_refused_is_queued_once_its_target_takes_it() {
        const OTHER: &str = "01a00000-0000-7000-8000-0000000000d2";
        let (dir, folder) = folder_beside_shelves(serde_json::json!({ "query": {} }));
        let held_as = |r#type: &str, version: i64| {
            let mut item = crate::store::testing::wire_item(
                OTHER,
                r#type,
                "active",
                "2026-01-01T00:00:00Z",
                serde_json::json!({ "title": "other" }),
            );
            item.version = version;
            crate::store::upsert_item(
                &folder.core.conn().unwrap(),
                &item,
                None,
                &Default::default(),
            )
            .unwrap();
        };
        held_as("core.note", 1);
        std::fs::write(
            dir.path().join("a.md"),
            format!("---\nin-collection: \"[[{OTHER}]]\"\n---\nbody\n"),
        )
        .unwrap();
        let report = folder.scan().unwrap();
        assert_eq!(refused_at(&report, "a.md").len(), 1, "{report:?}");
        let edges = queued_kinds(&folder, WriteKind::CreateEdge);

        // Another machine makes the other item a collection; the file is
        // left as it was.
        held_as("core.collection", 2);
        let again = folder.scan().unwrap();
        assert!(refused_at(&again, "a.md").is_empty(), "{again:?}");
        assert_eq!(queued_kinds(&folder, WriteKind::CreateEdge), edges + 1);
        let bound = state::bound_at(&folder.core.conn().unwrap(), "a.md")
            .unwrap()
            .unwrap();
        assert!(bound.writes.refused.is_empty(), "{bound:?}");
        assert!(bound.held.is_none(), "{bound:?}");
        let shelved = folder
            .core
            .edges_from(&bound.item_id)
            .unwrap()
            .into_iter()
            .find(|edge| edge.edge_type == "in-collection")
            .expect("the line's edge is queued");
        assert_eq!(shelved.to_id, OTHER);
        assert!(
            bound.writes.queued.iter().any(|queued| folder
                .core
                .queue()
                .unwrap()
                .iter()
                .any(|row| row.id == queued.id && row.edge_id.as_deref() == Some(&shelved.id))),
            "{bound:?}"
        );
    }

    #[test]
    fn a_retype_that_takes_out_the_line_refusing_it_is_queued_in_one_save() {
        const NOTE: &str = "01a00000-0000-7000-8000-0000000000c2";
        let (dir, folder) = folder_beside_shelves(serde_json::json!({ "query": {} }));
        {
            let conn = folder.core.conn().unwrap();
            crate::store::put_server_item(
                &conn,
                &crate::store::testing::note(NOTE, "n", "", "2026-01-01T00:00:00Z"),
                None,
                &marfa_rules::catalog::Catalog::empty(),
            )
            .unwrap();
            crate::store::put_server_edge(
                &conn,
                &crate::store::testing::wire_edge("shelved", NOTE, SHELF, "in-collection"),
            )
            .unwrap();
        }
        let file = |r#type: &str, shelved: bool| {
            let line = if shelved {
                format!("in-collection: \"[[{SHELF}]]\"\n")
            } else {
                String::new()
            };
            format!("---\nmarfa_id: {NOTE}\nmarfa_version: 1\ntype: {type}\ntitle: n\n{line}---\n")
        };
        std::fs::write(dir.path().join("n.md"), file("core.note", true)).unwrap();
        let first = folder.scan().unwrap();
        assert!(refused_at(&first, "n.md").is_empty(), "{first:?}");
        let updates = queued_kinds(&folder, WriteKind::UpdateItem);
        let deletes = queued_kinds(&folder, WriteKind::DeleteEdge);

        // The type changed and the line kept, the retype is refused.
        std::fs::write(dir.path().join("n.md"), file("core.collection", true)).unwrap();
        let kept = folder.scan().unwrap();
        let refused = refused_at(&kept, "n.md");
        assert_eq!(refused.len(), 1, "{kept:?}");
        assert!(
            refused[0].contains("edge_constraint_violation"),
            "{refused:?}"
        );
        assert_eq!(queued_kinds(&folder, WriteKind::UpdateItem), updates);
        assert_eq!(queued_kinds(&folder, WriteKind::DeleteEdge), deletes);
        assert_eq!(folder.core.get(NOTE).unwrap().unwrap().r#type, "core.note");

        // The line taken out in the same save, one scan queues its removal
        // and then the retype.
        std::fs::write(dir.path().join("n.md"), file("core.collection", false)).unwrap();
        let taken = folder.scan().unwrap();
        assert!(refused_at(&taken, "n.md").is_empty(), "{taken:?}");
        assert!(taken.flagged.iter().all(|f| f.path != "n.md"), "{taken:?}");
        assert_eq!(
            folder.core.get(NOTE).unwrap().unwrap().r#type,
            "core.collection"
        );
        let queue = folder.core.queue().unwrap();
        let at = |kind: WriteKind| {
            queue
                .iter()
                .rposition(|row| row.kind == kind)
                .unwrap_or_else(|| panic!("no {kind:?} queued"))
        };
        assert_eq!(queued_kinds(&folder, WriteKind::DeleteEdge), deletes + 1);
        assert_eq!(queued_kinds(&folder, WriteKind::UpdateItem), updates + 1);
        assert!(
            at(WriteKind::DeleteEdge) < at(WriteKind::UpdateItem),
            "{queue:?}"
        );
        let bound = state::bound_at(&folder.core.conn().unwrap(), "n.md")
            .unwrap()
            .unwrap();
        assert!(bound.held.is_none(), "{bound:?}");
        assert!(bound.lines.is_empty(), "{bound:?}");
        for row in [
            &queue[at(WriteKind::DeleteEdge)],
            &queue[at(WriteKind::UpdateItem)],
        ] {
            assert!(
                bound.writes.queued.iter().any(|queued| queued.id == row.id),
                "{row:?} is not the file's: {bound:?}"
            );
        }
        // Nothing is left to send at the next scan.
        let settled = folder.scan().unwrap();
        assert!(
            settled.flagged.iter().all(|f| f.path != "n.md"),
            "{settled:?}"
        );
        assert_eq!(queued_kinds(&folder, WriteKind::DeleteEdge), deletes + 1);
    }

    #[test]
    fn a_line_taken_out_with_a_retype_another_edge_refuses_stays_taken_out() {
        const NOTE: &str = "01a00000-0000-7000-8000-0000000000c3";
        const ELSEWHERE: &str = "01a00000-0000-7000-8000-0000000000b3";
        let (dir, folder) = folder_beside_shelves(serde_json::json!({ "query": {} }));
        {
            let conn = folder.core.conn().unwrap();
            crate::store::upsert_item(
                &conn,
                &crate::store::testing::wire_item(
                    ELSEWHERE,
                    "core.collection",
                    "active",
                    "2026-01-01T00:00:00Z",
                    serde_json::json!({ "title": ELSEWHERE }),
                ),
                None,
                &Default::default(),
            )
            .unwrap();
            crate::store::put_server_item(
                &conn,
                &crate::store::testing::note(NOTE, "n", "", "2026-01-01T00:00:00Z"),
                None,
                &marfa_rules::catalog::Catalog::empty(),
            )
            .unwrap();
            for (id, shelf) in [("shelved", SHELF), ("elsewhere", ELSEWHERE)] {
                crate::store::put_server_edge(
                    &conn,
                    &crate::store::testing::wire_edge(id, NOTE, shelf, "in-collection"),
                )
                .unwrap();
            }
        }
        let file = |r#type: &str, line: &str| {
            format!("---\nmarfa_id: {NOTE}\nmarfa_version: 1\ntype: {type}\ntitle: n\n{line}---\n")
        };
        std::fs::write(
            dir.path().join("n.md"),
            file("core.note", &format!("in-collection: \"[[{SHELF}]]\"\n")),
        )
        .unwrap();
        let first = folder.scan().unwrap();
        assert!(refused_at(&first, "n.md").is_empty(), "{first:?}");
        let updates = queued_kinds(&folder, WriteKind::UpdateItem);

        // The edge the file never showed still refuses the retype; the line
        // taken out is removed all the same, and the file's.
        std::fs::write(dir.path().join("n.md"), file("core.collection", "")).unwrap();
        let report = folder.scan().unwrap();
        assert_eq!(refused_at(&report, "n.md").len(), 1, "{report:?}");
        assert_eq!(queued_kinds(&folder, WriteKind::UpdateItem), updates);
        assert_eq!(queued_kinds(&folder, WriteKind::DeleteEdge), 1);
        let targets: Vec<String> = folder
            .core
            .edges_from(NOTE)
            .unwrap()
            .into_iter()
            .filter(|edge| edge.edge_type == "in-collection")
            .map(|edge| edge.to_id)
            .collect();
        assert_eq!(targets, [ELSEWHERE.to_string()]);
        let bound = state::bound_at(&folder.core.conn().unwrap(), "n.md")
            .unwrap()
            .unwrap();
        assert!(bound.lines.is_empty(), "{bound:?}");
        let delete = folder
            .core
            .queue()
            .unwrap()
            .into_iter()
            .find(|row| row.kind == WriteKind::DeleteEdge)
            .unwrap();
        assert!(
            bound
                .writes
                .queued
                .iter()
                .any(|queued| queued.id == delete.id),
            "{bound:?}"
        );

        // Held, it is asked again, refused again, and removes nothing twice.
        let again = folder.scan().unwrap();
        assert_eq!(refused_at(&again, "n.md").len(), 1, "{again:?}");
        assert_eq!(queued_kinds(&folder, WriteKind::DeleteEdge), 1);
    }

    const NOTE: &str = "01a00000-0000-7000-8000-0000000000e1";
    const FIRST: &str = "01a00000-0000-7000-8000-0000000000e2";
    const SECOND: &str = "01a00000-0000-7000-8000-0000000000e3";

    /// A note whose file moved its `in-thread` edge to `SECOND`, answered
    /// that another machine deleted the edge first, and the move's write.
    fn move_that_found_its_edge_gone() -> (ScannedDir, Folder, crate::model::QueuedWrite) {
        let (dir, folder) = folder_beside_shelves(serde_json::json!({ "query": {} }));
        let held = |id: &str, title: &str, state: &str| {
            let mut item = crate::store::testing::note(id, title, "", "2026-01-01T00:00:00Z");
            item.state = state.into();
            crate::store::put_server_item(
                &folder.core.conn().unwrap(),
                &item,
                None,
                &marfa_rules::catalog::Catalog::empty(),
            )
            .unwrap();
        };
        held(NOTE, "a", "active");
        held(FIRST, "first", "active");
        held(SECOND, "second", "active");
        crate::store::put_server_edge(
            &folder.core.conn().unwrap(),
            &crate::store::testing::wire_edge("threaded", NOTE, FIRST, "in-thread"),
        )
        .unwrap();
        let file = |thread: &str| {
            format!(
                "---\nmarfa_id: {NOTE}\nmarfa_version: 1\ntitle: a\nin-thread: \"[[{thread}]]\"\n---\n"
            )
        };
        std::fs::write(dir.path().join("a.md"), file(FIRST)).unwrap();
        folder.scan().unwrap();
        std::fs::write(dir.path().join("a.md"), file(SECOND)).unwrap();
        folder.scan().unwrap();
        let moved = folder
            .core
            .queue()
            .unwrap()
            .into_iter()
            .find(|row| {
                row.kind == WriteKind::UpdateEdge && row.edge_id.as_deref() == Some("threaded")
            })
            .expect("the move is queued");
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                "UPDATE queue SET verdict = 'refused', reason = 'edge_not_found' WHERE id = ?1",
                [&moved.id],
            )
            .unwrap();
        (dir, folder, moved)
    }

    #[test]
    fn an_edge_remade_after_its_move_found_it_gone_is_held_where_the_copy_refuses_it() {
        let (_dir, folder, moved) = move_that_found_its_edge_gone();
        let mut second = crate::store::testing::note(SECOND, "second", "", "2026-01-01T00:00:00Z");
        second.state = "trashed".into();
        crate::store::put_server_item(
            &folder.core.conn().unwrap(),
            &second,
            None,
            &marfa_rules::catalog::Catalog::empty(),
        )
        .unwrap();

        assert_eq!(folder.make_edges_gone_before_their_move().unwrap(), 0);
        let bound = state::bound_at(&folder.core.conn().unwrap(), "a.md")
            .unwrap()
            .unwrap();
        assert!(
            !bound
                .writes
                .queued
                .iter()
                .any(|queued| queued.id == moved.id),
            "{bound:?}"
        );
        let refused = bound
            .writes
            .refused
            .iter()
            .find(|refused| {
                refused.change
                    == state::Change::Edge {
                        line: state::Line {
                            edge_type: "in-thread".into(),
                            end: marfa_rules::catalog::End::From,
                            other: SECOND.into(),
                        },
                        shown: true,
                    }
            })
            .unwrap_or_else(|| panic!("{bound:?}"));
        assert!(refused.reason.contains("item_not_found"), "{refused:?}");
    }

    #[test]
    fn an_edge_remade_after_its_move_found_it_gone_waits_while_a_removal_holds_its_source() {
        use crate::store::Removing;
        for (state, by) in [("active", Removing::Trash), ("trashed", Removing::Purge)] {
            let (dir, folder, moved) = move_that_found_its_edge_gone();
            let text = std::fs::read_to_string(dir.path().join("a.md")).unwrap();
            set_item_state(&folder, NOTE, state);
            let held = hold_for(&folder, NOTE, by);
            let remade = |folder: &Folder| queued_between(folder, NOTE, SECOND);
            for _ in 0..2 {
                assert_eq!(folder.make_edges_gone_before_their_move().unwrap(), 0);
                folder.hold_refused().unwrap();
                let writes = state::bound_at(&folder.core.conn().unwrap(), "a.md")
                    .unwrap()
                    .unwrap()
                    .writes;
                assert!(
                    writes.queued.iter().any(|queued| queued.id == moved.id),
                    "{state}: {writes:?}"
                );
                assert!(writes.refused.is_empty(), "{state}: {writes:?}");
                assert_eq!(remade(&folder), 0);
            }
            assert_eq!(
                std::fs::read_to_string(dir.path().join("a.md")).unwrap(),
                text
            );

            drop(held);
            set_item_state(&folder, NOTE, "active");
            assert_eq!(folder.make_edges_gone_before_their_move().unwrap(), 1);
            assert_eq!(remade(&folder), 1, "{state}");
            assert_eq!(folder.make_edges_gone_before_their_move().unwrap(), 0);
        }
    }

    /// An image's id, where it is placed, the bytes its item holds and the
    /// bytes at that path on the disk, if any.
    type Image<'a> = (&'a str, &'a str, &'a [u8], Option<&'a [u8]>);

    /// A folder whose query holds notes alone, added again over its own files
    /// with nothing of its own state left: the copy holds what the server
    /// does, a note placed at `Note.md` that embeds every image where
    /// `embedded`, and each image placed at its path and, where `attached`,
    /// attached to the note.
    fn added_again_over_embeds(
        n: usize,
        images: &[Image<'_>],
        attached: bool,
        embedded: bool,
    ) -> (ScannedDir, Folder) {
        let folder_id = format!("01a00000-0000-7000-8000-0000000024{n:02}");
        let (_, registry) = registry::tests::own_registry();
        let (dir, folder) = folder_with(
            &folder_id,
            serde_json::json!({ "query": { "types": ["core.note"] } }),
            Some(serde_json::json!([])),
        );
        let dir = ScannedDir {
            dir,
            _registry: registry,
        };
        let note = format!("01a00000-0000-7000-8000-0000000025{n:02}");
        let embeds: String = images
            .iter()
            .filter(|_| embedded)
            .map(|(_, path, _, _)| format!("![image]({path})\n"))
            .collect();
        let body = format!("The images.\n\n{embeds}");
        let at = "2026-01-01T00:00:00Z";
        let conn = folder.core.conn().unwrap();
        let catalog = crate::catalog::load(&conn).unwrap();
        let placed = |id: &str, source: &str, path: &str| {
            let mut edge =
                crate::store::testing::wire_edge(id, source, &folder_id, placement::PLACEMENT_EDGE);
            edge.properties.insert("path".into(), path.into());
            crate::store::put_server_edge(&conn, &edge).unwrap();
        };
        crate::store::put_server_item(
            &conn,
            &crate::store::testing::note(&note, "Note", &body, at),
            None,
            &catalog,
        )
        .unwrap();
        placed(&format!("placed-{note}"), &note, "Note.md");
        for (id, path, held, _) in images {
            let item = crate::store::testing::wire_item(
                id,
                "core.file.image",
                "active",
                at,
                serde_json::json!({
                    "title": path.rsplit('/').next().unwrap(),
                    "blob_ref": crate::blob::name_of(held),
                    "mime_type": "image/png",
                }),
            );
            crate::store::put_server_item(&conn, &item, None, &catalog).unwrap();
            placed(&format!("placed-{id}"), id, path);
            if attached {
                let edge = crate::store::testing::wire_edge(
                    &format!("attached-{id}"),
                    id,
                    &note,
                    ATTACHMENT_EDGE,
                );
                crate::store::put_server_edge(&conn, &edge).unwrap();
            }
        }
        drop(conn);
        std::fs::write(
            dir.path().join("Note.md"),
            format!("---\ntitle: Note\nmarfa_id: {note}\nmarfa_version: 1\n---\n{body}"),
        )
        .unwrap();
        for (_, path, _, on_disk) in images {
            if let Some(bytes) = on_disk {
                let file = dir.path().join(path);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, bytes).unwrap();
            }
        }
        (dir, folder)
    }

    fn created(folder: &Folder) -> usize {
        folder
            .core
            .queue()
            .unwrap()
            .iter()
            .filter(|write| write.kind == crate::model::WriteKind::CreateItem)
            .count()
    }

    fn bound_item(folder: &Folder, path: &str) -> Option<String> {
        state::bound_at(&folder.core.conn().unwrap(), path)
            .unwrap()
            .map(|bound| bound.item_id)
    }

    #[test]
    fn a_folder_added_again_takes_back_the_images_its_notes_embed() {
        let photo = b"\x89PNG\r\n\x1a\nphoto".as_slice();
        let [one, two] = [
            "01a00000-0000-7000-8000-0000000026a1",
            "01a00000-0000-7000-8000-0000000026a2",
        ];
        // The witness: an image attached to no note the folder holds is not
        // the folder's, so its file is sent as new.
        let (_dir, folder) = added_again_over_embeds(
            0,
            &[(one, "Pictures/photo.png", photo, Some(photo))],
            false,
            true,
        );
        folder.scan().unwrap();
        assert_eq!(created(&folder), 1);
        assert_ne!(
            bound_item(&folder, "Pictures/photo.png").as_deref(),
            Some(one)
        );

        // The same bytes at two paths: each file is the item placed at its own.
        let (_dir, folder) = added_again_over_embeds(
            1,
            &[
                (one, "Pictures/photo.png", photo, Some(photo)),
                (two, "Copies/photo.png", photo, Some(photo)),
            ],
            true,
            true,
        );
        let report = folder.scan().unwrap();
        assert_eq!(created(&folder), 0, "{report:?}");
        assert_eq!(
            bound_item(&folder, "Pictures/photo.png").as_deref(),
            Some(one)
        );
        assert_eq!(
            bound_item(&folder, "Copies/photo.png").as_deref(),
            Some(two)
        );
    }

    #[test]
    fn a_folder_added_again_takes_back_a_large_embedded_image() {
        let large: Vec<u8> = (0..8 << 20).map(|at| (at % 251) as u8).collect();
        let id = "01a00000-0000-7000-8000-0000000026b1";
        let (_dir, folder) = added_again_over_embeds(
            2,
            &[(id, "Pictures/large.png", &large, Some(&large))],
            true,
            true,
        );
        folder.scan().unwrap();
        assert_eq!(created(&folder), 0);
        assert_eq!(
            bound_item(&folder, "Pictures/large.png").as_deref(),
            Some(id)
        );
    }

    #[test]
    fn a_folder_added_again_takes_back_no_embedded_image_whose_bytes_or_path_differ() {
        let (held, changed) = (
            b"\x89PNG\r\n\x1a\nheld".as_slice(),
            b"\x89PNG\r\n\x1a\nnew".as_slice(),
        );
        let [kept, elsewhere] = [
            "01a00000-0000-7000-8000-0000000026c1",
            "01a00000-0000-7000-8000-0000000026c2",
        ];
        // Bytes changed while the folder was off this machine: a new item,
        // and the item's own bytes are written beside it, so nothing is lost.
        let (_dir, folder) = added_again_over_embeds(
            3,
            &[(kept, "Pictures/photo.png", held, Some(changed))],
            true,
            true,
        );
        folder.scan().unwrap();
        assert_eq!(created(&folder), 1);
        assert_ne!(
            bound_item(&folder, "Pictures/photo.png").as_deref(),
            Some(kept)
        );

        // The bytes of an item placed elsewhere, whose own file is not here.
        let (dir, folder) = added_again_over_embeds(
            4,
            &[(elsewhere, "Elsewhere/photo.png", held, None)],
            true,
            true,
        );
        std::fs::create_dir_all(dir.path().join("Pictures")).unwrap();
        std::fs::write(dir.path().join("Pictures/photo.png"), held).unwrap();
        std::fs::write(
            dir.path().join("Note.md"),
            std::fs::read_to_string(dir.path().join("Note.md"))
                .unwrap()
                .replace("Elsewhere/photo.png", "Pictures/photo.png"),
        )
        .unwrap();
        folder.scan().unwrap();
        assert_eq!(created(&folder), 1);
        assert_ne!(
            bound_item(&folder, "Pictures/photo.png").as_deref(),
            Some(elsewhere)
        );
    }

    #[test]
    fn a_folder_added_again_takes_back_no_image_only_another_file_embeds() {
        let photo = b"\x89PNG\r\n\x1a\nphoto".as_slice();
        let id = "01a00000-0000-7000-8000-0000000026d1";
        // Attached to the note, which embeds it nowhere; another Markdown
        // file embeds it, and the image is not attached to that one.
        let (dir, folder) = added_again_over_embeds(
            5,
            &[(id, "Pictures/photo.png", photo, Some(photo))],
            true,
            false,
        );
        std::fs::write(
            dir.path().join("Other.md"),
            "---\ntitle: Other\n---\n![image](Pictures/photo.png)\n",
        )
        .unwrap();
        folder.scan().unwrap();
        assert_ne!(
            bound_item(&folder, "Pictures/photo.png").as_deref(),
            Some(id)
        );
        // The new note, and the image as a new item.
        assert_eq!(created(&folder), 2);
    }

    /// `added_again_over_embeds` for one embedded and attached image whose
    /// item the copy does not hold, beside a new note, scanned against a
    /// server that answers the image's reads with `answers`, or against none
    /// that answers at all, renewing a refused credential with what `renew`
    /// makes of the folder's directory.
    fn scanned_over_an_unread_attachment(
        n: usize,
        answers: Option<Vec<crate::scripted::Answer>>,
        renew: Option<fn(&std::path::Path) -> crate::http::Renew>,
    ) -> (
        Result<ScanReport>,
        Folder,
        ScannedDir,
        Option<crate::scripted::Scripted>,
    ) {
        let (folder, dir, server, _) = over_an_unread_attachment(n, answers, renew, |dir| {
            std::fs::write(dir.join("New.md"), "A new note.\n").unwrap();
        });
        let scanned = folder.scan();
        if let Some(server) = &server {
            assert!(!server.seen("/items/bulk-get").is_empty());
        }
        (scanned, folder, dir, server)
    }

    /// The folder `added_again_over_embeds` makes for one embedded and
    /// attached image whose item the copy does not hold, opened against a
    /// server that answers the image's reads with `answers`, or against none
    /// that answers at all, and the image's id. `prepare` sets up the
    /// directory before it is opened.
    fn over_an_unread_attachment(
        n: usize,
        answers: Option<Vec<crate::scripted::Answer>>,
        renew: Option<fn(&std::path::Path) -> crate::http::Renew>,
        prepare: impl FnOnce(&std::path::Path),
    ) -> (
        Folder,
        ScannedDir,
        Option<crate::scripted::Scripted>,
        &'static str,
    ) {
        let photo = b"\x89PNG\r\n\x1a\nphoto".as_slice();
        let id = "01a00000-0000-7000-8000-0000000026e1";
        let (dir, folder) = added_again_over_embeds(
            n,
            &[(id, "Pictures/photo.png", photo, Some(photo))],
            true,
            true,
        );
        {
            let conn = folder.core.conn().unwrap();
            crate::store::evict_item(&conn, id, &[ATTACHMENT_EDGE.to_string()]).unwrap();
            crate::store::meta_set(&conn, crate::store::META_EVENT_CURSOR, "10").unwrap();
            crate::store::meta_set(&conn, crate::reach::FENCE, crate::scripted::FENCE).unwrap();
            crate::store::meta_set(
                &conn,
                crate::store::META_INSTANCE_ID,
                crate::scripted::INSTANCE,
            )
            .unwrap();
            crate::store::meta_set(&conn, crate::store::META_SLICE_TYPES, "[\"core.note\"]")
                .unwrap();
            crate::store::meta_set(&conn, crate::store::META_SLICE_TIER, "library").unwrap();
        }
        let attachments = folder.core.edges_of_type(ATTACHMENT_EDGE).unwrap();
        assert_eq!(attachments.len(), 1);
        assert!(folder.core.get(id).unwrap().is_none());
        drop(folder);
        prepare(dir.path());
        let server = answers.map(|answers| {
            let server = crate::scripted::Scripted::start();
            // The bulk door leaves out an id it holds nothing of, where a read
            // by id answers 404.
            server.on(
                "/items/bulk-get",
                answers
                    .into_iter()
                    .map(|answer| match answer {
                        crate::scripted::Answer::Json { status: 404, .. } => {
                            crate::scripted::json(200, r#"{"data":[],"metadata":[],"listed":[]}"#)
                        }
                        other => other,
                    })
                    .map(crate::scripted::certified)
                    .collect(),
            );
            // The bin, which a read that finds nothing asks next.
            server.on(
                "/items",
                vec![crate::scripted::certified(crate::scripted::json(
                    200,
                    r#"{"data":[],"next_cursor":null}"#,
                ))],
            );
            server
        });
        // Offline: a port nothing listens on.
        let url = server.as_ref().map_or_else(
            || {
                let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                format!("http://127.0.0.1:{}", closed.local_addr().unwrap().port())
            },
            crate::scripted::Scripted::url,
        );
        let folder = Folder::open(
            dir.path(),
            Some(crate::Server {
                url,
                key: "fixture".into(),
            }),
        )
        .unwrap();
        if let Some(renew) = renew {
            folder.core.renew_credential_with(renew(dir.path()));
        }
        (folder, dir, server, id)
    }

    #[test]
    fn a_scan_holds_a_file_an_unreadable_attachment_may_be_and_sends_the_rest() {
        use crate::scripted::refusal;

        // The witness: an image the server says is gone is not the file's
        // item, so the file is sent as new beside the new note.
        let (scanned, folder, _dir, _server) =
            scanned_over_an_unread_attachment(6, Some(vec![refusal(404, "item_not_found")]), None);
        let report = scanned.unwrap();
        assert_eq!(created(&folder), 2, "{report:?}");
        assert!(report.flagged.is_empty(), "{report:?}");

        // A renewal that cannot reach its keychain, as on a locked device.
        let locked: fn(&std::path::Path) -> crate::http::Renew =
            |_| Box::new(|_| Err(CoreError::Network("the keychain is locked".into())));
        let mut failed = Vec::new();
        for (case, answers, renew) in [
            ("409", Some(vec![refusal(409, "conflict")]), None),
            ("400", Some(vec![refusal(400, "invalid_request")]), None),
            ("offline", None, None),
            (
                "renewal unreachable",
                Some(vec![refusal(401, "unauthorized")]),
                Some(locked),
            ),
        ] {
            let (scanned, folder, _dir, _server) =
                scanned_over_an_unread_attachment(7, answers, renew);
            let report = match scanned {
                Ok(report) => report,
                Err(error) => {
                    failed.push(format!("{case}: the scan failed: {error}"));
                    continue;
                }
            };
            let held: Vec<_> = report
                .flagged
                .iter()
                .map(|flagged| (flagged.path.as_str(), flagged.flag))
                .collect();
            // The new note alone is sent.
            if created(&folder) != 1
                || bound_item(&folder, "New.md").is_none()
                || bound_item(&folder, "Pictures/photo.png").is_some()
                || held != [("Pictures/photo.png", "waiting")]
                || !report.flagged[0].reason.contains("cannot be read yet")
            {
                failed.push(format!("{case}: {} created, {report:?}", created(&folder)));
            }
        }
        assert!(failed.is_empty(), "{failed:#?}");

        // A refused credential is no one file's: the scan ends, as a pull's
        // fetch of bytes does, with the copy the refusal ended.
        let (scanned, _folder, _dir, _server) =
            scanned_over_an_unread_attachment(8, Some(vec![refusal(401, "unauthorized")]), None);
        assert!(
            matches!(
                &scanned,
                Err(CoreError::CopyExpired { reason, .. }) if reason == "credential_ended"
            ),
            "{scanned:?}"
        );

        // A copy that changed while the image was read ends the scan with
        // the error a watch runs the pass again on: here the pins move while
        // the credential is renewed.
        let moved: fn(&std::path::Path) -> crate::http::Renew = |dir| {
            let store = dir.join(STATE_DIR).join("core.sqlite");
            Box::new(move |_| {
                let conn = rusqlite::Connection::open(&store).unwrap();
                crate::reach::pins_changed(&conn).unwrap();
                Ok("renewed".into())
            })
        };
        let (scanned, _folder, _dir, _server) = scanned_over_an_unread_attachment(
            9,
            Some(vec![
                refusal(401, "unauthorized"),
                refusal(404, "item_not_found"),
            ]),
            Some(moved),
        );
        assert!(
            scanned.as_ref().is_err_and(super::copy_changed),
            "{scanned:?}"
        );
    }

    /// `over_an_unread_attachment` with a second note in the copy, pulled:
    /// the note that embeds and has the image attached is `Note.md`, and the
    /// other is `Other.md`, neither written yet.
    fn pulled_over_an_unread_attachment(
        n: usize,
        answers: Vec<crate::scripted::Answer>,
        renew: Option<fn(&std::path::Path) -> crate::http::Renew>,
    ) -> (
        Result<PullReport>,
        Folder,
        ScannedDir,
        crate::scripted::Scripted,
        &'static str,
    ) {
        let (folder, dir, server, id) = over_an_unread_attachment(n, Some(answers), renew, |dir| {
            std::fs::remove_file(dir.join("Note.md")).unwrap();
        });
        {
            let conn = folder.core.conn().unwrap();
            let catalog = crate::catalog::load(&conn).unwrap();
            crate::store::put_server_item(
                &conn,
                &crate::store::testing::note(
                    "01a00000-0000-7000-8000-0000000027a1",
                    "Other",
                    "Another note.",
                    "2026-01-01T00:00:00Z",
                ),
                None,
                &catalog,
            )
            .unwrap();
        }
        let pulled = folder.pull();
        (pulled, folder, dir, server.unwrap(), id)
    }

    /// What the pull flagged of the attachments it could not read, each as
    /// the document's path, the attachment and the reason.
    fn unread_attachments(report: &PullReport) -> Vec<(&str, Option<&str>, &str)> {
        report
            .embeds
            .iter()
            .filter(|flagged| flagged.flag == "attachment")
            .map(|flagged| {
                (
                    flagged.path.as_str(),
                    flagged.item.as_deref(),
                    flagged.reason.as_str(),
                )
            })
            .collect()
    }

    #[test]
    fn a_pull_holds_the_attachment_whose_read_is_refused_and_writes_the_rest() {
        use crate::scripted::refusal;

        // The witness: an attachment the server says is gone is neither
        // written nor reported, and the rest is written.
        let (pulled, dir_folder, dir, _server, _) =
            pulled_over_an_unread_attachment(10, vec![refusal(404, "item_not_found")], None);
        let report = pulled.unwrap();
        assert_eq!(report.written, 2, "{report:?}");
        assert!(unread_attachments(&report).is_empty(), "{report:?}");
        assert!(dir.path().join("Note.md").is_file() && dir.path().join("Other.md").is_file());
        drop(dir_folder);

        let mut failed = Vec::new();
        for (case, answer, said) in [
            ("409", refusal(409, "conflict"), "409"),
            ("400", refusal(400, "invalid_request"), "invalid_request"),
        ] {
            let (pulled, folder, dir, server, id) =
                pulled_over_an_unread_attachment(11, vec![answer.clone(), answer], None);
            let report = match pulled {
                Ok(report) => report,
                Err(error) => {
                    failed.push(format!("{case}: the pull failed: {error}"));
                    continue;
                }
            };
            let held = unread_attachments(&report);
            if report.written != 2
                || !dir.path().join("Note.md").is_file()
                || !dir.path().join("Other.md").is_file()
                || held.len() != 1
                || held[0].0 != "Note.md"
                || held[0].1 != Some(id)
                || !held[0].2.contains(said)
                || !held[0].2.contains(id)
                || !held[0].2.contains("cannot be read")
            {
                failed.push(format!("{case}: {report:?}"));
                continue;
            }
            // Not marked done: no pin is recorded, so the next pull asks
            // again and reports it again.
            let recorded = state::edge_ends(&folder.core.conn().unwrap()).unwrap();
            if recorded.iter().any(|(end, _)| end == id) {
                failed.push(format!("{case}: the attachment was recorded as held"));
            }
            let again = folder.pull().unwrap();
            if server.seen("/items/bulk-get").len() != 2
                || unread_attachments(&again).len() != 1
                || again.written != 0
            {
                failed.push(format!(
                    "{case}: the second pull {again:?}, asked {} times",
                    server.seen("/items/bulk-get").len()
                ));
            }
        }
        assert!(failed.is_empty(), "{failed:#?}");

        // A refused credential is no one attachment's: the pull ends, with
        // the copy the refusal ended.
        let (pulled, _folder, _dir, _server, _) =
            pulled_over_an_unread_attachment(12, vec![refusal(401, "unauthorized")], None);
        assert!(
            matches!(
                &pulled,
                Err(CoreError::CopyExpired { reason, .. }) if reason == "credential_ended"
            ),
            "{pulled:?}"
        );
    }

    /// The edge writes the folder's copy has queued, placements aside: a
    /// create as its source, type and target, and a delete as the id of the
    /// edge it takes out.
    fn queued_edge_writes(folder: &Folder) -> Vec<(&'static str, String, String, String)> {
        let conn = folder.core.conn().unwrap();
        let mut found = Vec::new();
        for row in crate::store::waiting_writes(&conn).unwrap() {
            match row.kind {
                WriteKind::CreateEdge => {
                    let end = |field: &str| row.body[field].as_str().unwrap().to_string();
                    found.push(("create", end("from_id"), end("edge_type"), end("to_id")));
                }
                WriteKind::DeleteEdge => found.push((
                    "delete",
                    row.edge_id.clone().unwrap(),
                    String::new(),
                    String::new(),
                )),
                _ => {}
            }
        }
        found.retain(|(_, _, edge_type, _)| edge_type != PLACEMENT_EDGE);
        found.sort();
        found
    }

    #[test]
    fn a_folder_reads_its_embeds_again_once_and_keeps_only_an_outside_file_s_attachment() {
        for (types, inside) in [
            (serde_json::json!(["core.note"]), false),
            (serde_json::json!(["core.note", "core.file"]), true),
        ] {
            let (dir, folder) =
                scanned_folder_with(serde_json::json!({ "query": { "types": types } }), None);
            std::fs::write(dir.path().join("photo.png"), [7, 7, 5]).unwrap();
            std::fs::write(
                dir.path().join("a.md"),
                "---\ntitle: A\n---\n![](photo.png)\n",
            )
            .unwrap();
            folder.scan().unwrap();
            let (a, file) = (landed(&folder, "a.md"), landed(&folder, "photo.png"));
            // As the earlier rule left it: the embed made the file's
            // `attached-to` edge alone, and the record names it as a line.
            {
                let conn = folder.core.conn().unwrap();
                conn.execute("DELETE FROM queue", []).unwrap();
                conn.execute(
                    "DELETE FROM edges WHERE edge_type IN (?1, ?2)",
                    [LINK_EDGE, ATTACHMENT_EDGE],
                )
                .unwrap();
                let edge = crate::store::testing::wire_edge("embedded", &file, &a, ATTACHMENT_EDGE);
                crate::store::put_server_edge(&conn, &edge).unwrap();
                let bound = state::bound_at(&conn, "a.md").unwrap().unwrap();
                state::bind(
                    &conn,
                    &state::Bound {
                        links: Vec::new(),
                        embeds: Vec::new(),
                        lines: vec![state::Line {
                            edge_type: ATTACHMENT_EDGE.into(),
                            end: marfa_rules::catalog::End::To,
                            other: file.clone(),
                        }],
                        ..bound
                    },
                )
                .unwrap();
                crate::store::meta_delete(&conn, scan::EMBEDS_REREAD).unwrap();
            }
            folder.scan().unwrap();
            let mut wanted = vec![("create", a.clone(), LINK_EDGE.to_string(), file.clone())];
            if inside {
                wanted.push(("delete", "embedded".into(), String::new(), String::new()));
            }
            wanted.sort();
            assert_eq!(queued_edge_writes(&folder), wanted, "inside: {inside}");

            // Once: a later pass over the same files reads no edge again.
            folder
                .core
                .conn()
                .unwrap()
                .execute("DELETE FROM queue", [])
                .unwrap();
            folder.scan().unwrap();
            assert_eq!(queued_edge_writes(&folder), [], "inside: {inside}");
        }
    }

    #[test]
    fn an_embed_taken_out_leaves_its_attachment_written_as_a_line() {
        let (dir, folder) = scanned_folder_with(
            serde_json::json!({ "query": { "types": ["core.note"] } }),
            None,
        );
        std::fs::write(dir.path().join("photo.png"), [7, 7, 5]).unwrap();
        std::fs::write(
            dir.path().join("a.md"),
            "---\ntitle: A\n---\nsee ![](photo.png)\n",
        )
        .unwrap();
        folder.scan().unwrap();
        let (a, file) = (landed(&folder, "a.md"), landed(&folder, "photo.png"));
        folder.pull().unwrap();
        assert!(
            !std::fs::read_to_string(dir.path().join("a.md"))
                .unwrap()
                .contains("has-attachment"),
            "a line repeats the attachment the embed shows"
        );

        std::fs::write(dir.path().join("a.md"), "---\ntitle: A\n---\nsee\n").unwrap();
        folder.scan().unwrap();
        let held = |edge_type: &str, from: &str, to: &str| {
            folder
                .core
                .edges_from(from)
                .unwrap()
                .iter()
                .any(|edge| edge.edge_type == edge_type && edge.to_id == to)
        };
        assert!(!held(LINK_EDGE, &a, &file), "the embed's reference stayed");
        assert!(
            held(ATTACHMENT_EDGE, &file, &a),
            "the attachment went with the embed"
        );
        folder.pull().unwrap();
        let text = std::fs::read_to_string(dir.path().join("a.md")).unwrap();
        assert!(
            text.contains("has-attachment: [\"[[photo.png]]\"]"),
            "the attachment the body no longer shows is in no line: {text}"
        );
    }

    #[test]
    fn an_embed_reads_as_the_attached_file_before_a_referenced_one_of_its_name() {
        let (_dir, folder) = scanned_folder();
        let conn = folder.core.conn().unwrap();
        let catalog = crate::catalog::load(&conn).unwrap();
        let at = "2026-01-01T00:00:00Z";
        let note = "01a00000-0000-7000-8000-000000002601";
        crate::store::put_server_item(
            &conn,
            &crate::store::testing::note(note, "Note", "![[pic.png]]", at),
            None,
            &catalog,
        )
        .unwrap();
        for (id, held, edge_type) in [
            (
                "01a00000-0000-7000-8000-000000002602",
                "attached",
                ATTACHMENT_EDGE,
            ),
            (
                "01a00000-0000-7000-8000-000000002603",
                "referenced",
                LINK_EDGE,
            ),
        ] {
            let item = crate::store::testing::wire_item(
                id,
                "core.file.image",
                "active",
                at,
                serde_json::json!({
                    "title": "pic.png",
                    "blob_ref": crate::blob::name_of(held.as_bytes()),
                    "mime_type": "image/png",
                }),
            );
            crate::store::put_server_item(&conn, &item, None, &catalog).unwrap();
            let (source, target) = if edge_type == ATTACHMENT_EDGE {
                (id, note)
            } else {
                (note, id)
            };
            let edge = crate::store::testing::wire_edge(held, source, target, edge_type);
            crate::store::put_server_edge(&conn, &edge).unwrap();
        }
        let host = crate::store::item_by_id(&conn, note).unwrap().unwrap();
        drop(conn);
        let shown = folder
            .shown_in(&host, "Note.md", "![[pic.png]]", &catalog)
            .unwrap();
        assert_eq!(
            shown
                .iter()
                .map(|shown| shown.item.as_deref())
                .collect::<Vec<_>>(),
            [Some("01a00000-0000-7000-8000-000000002602")],
            "the embed did not read as the file attached to the item"
        );
    }

    #[test]
    fn a_folder_reading_again_keeps_an_outside_file_s_attachment_a_link_also_names() {
        let (dir, folder) = scanned_folder_with(
            serde_json::json!({ "query": { "types": ["core.note"] } }),
            None,
        );
        std::fs::write(dir.path().join("photo.png"), [7, 7, 5]).unwrap();
        std::fs::write(
            dir.path().join("a.md"),
            "---\ntitle: A\n---\n[[photo.png]] ![](photo.png)\n",
        )
        .unwrap();
        folder.scan().unwrap();
        let (a, file) = (landed(&folder, "a.md"), landed(&folder, "photo.png"));
        // As the earlier rule left it: the link made the reference and
        // recorded it, and the embed made the attachment and recorded it as
        // a line.
        {
            let conn = folder.core.conn().unwrap();
            conn.execute("DELETE FROM queue", []).unwrap();
            conn.execute(
                "DELETE FROM edges WHERE edge_type IN (?1, ?2)",
                [LINK_EDGE, ATTACHMENT_EDGE],
            )
            .unwrap();
            for edge in [
                crate::store::testing::wire_edge("embedded", &file, &a, ATTACHMENT_EDGE),
                crate::store::testing::wire_edge("linked", &a, &file, LINK_EDGE),
            ] {
                crate::store::put_server_edge(&conn, &edge).unwrap();
            }
            let bound = state::bound_at(&conn, "a.md").unwrap().unwrap();
            state::bind(
                &conn,
                &state::Bound {
                    links: vec![file.clone()],
                    embeds: Vec::new(),
                    lines: vec![state::Line {
                        edge_type: ATTACHMENT_EDGE.into(),
                        end: marfa_rules::catalog::End::To,
                        other: file.clone(),
                    }],
                    ..bound
                },
            )
            .unwrap();
            crate::store::meta_delete(&conn, scan::EMBEDS_REREAD).unwrap();
        }
        folder.scan().unwrap();
        assert_eq!(
            queued_edge_writes(&folder),
            [],
            "the attachment of a file outside the query went"
        );
    }

    #[test]
    fn a_new_embed_of_an_outside_file_a_link_names_attaches_it() {
        let (dir, folder) = scanned_folder_with(
            serde_json::json!({ "query": { "types": ["core.note"] } }),
            None,
        );
        std::fs::write(dir.path().join("photo.png"), [7, 7, 5]).unwrap();
        // Another document's embed brings the file into the folder.
        std::fs::write(
            dir.path().join("b.md"),
            "---\ntitle: B\n---\n![](photo.png)\n",
        )
        .unwrap();
        folder.scan().unwrap();
        let file = landed(&folder, "photo.png");
        std::fs::write(
            dir.path().join("a.md"),
            format!("---\ntitle: A\n---\n[[{file}]]\n"),
        )
        .unwrap();
        folder.scan().unwrap();
        let a = landed(&folder, "a.md");
        let held = |edge_type: &str, from: &str, to: &str| {
            folder
                .core
                .edges_from(from)
                .unwrap()
                .iter()
                .any(|edge| edge.edge_type == edge_type && edge.to_id == to)
        };
        assert!(
            held(LINK_EDGE, &a, &file),
            "the link named no file, so the embed below is not one a link named first"
        );
        assert!(
            !held(ATTACHMENT_EDGE, &file, &a),
            "a link attached the file"
        );
        std::fs::write(
            dir.path().join("a.md"),
            format!("---\ntitle: A\n---\n[[{file}]] ![](photo.png)\n"),
        )
        .unwrap();
        folder.scan().unwrap();
        assert!(
            held(ATTACHMENT_EDGE, &file, &a),
            "a new embed of a file outside the query did not attach it"
        );
    }
}
