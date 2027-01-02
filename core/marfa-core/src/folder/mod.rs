mod access;
mod answered;
mod away;
pub(crate) mod bases;
mod basing;
mod beneath;
mod bounded;
mod conflicts;
mod default_edges;
mod descent;
mod detached;
mod disk;
pub mod document;
mod drain;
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
mod hold;
pub mod identity;
mod in_step;
mod judge;
mod landing;
mod left;
mod lines;
pub mod lists;
mod made;
mod met;
mod names;
mod paused;
pub(crate) mod placement;
mod preserve;
mod pull;
mod push;
mod refused;
mod relink;
mod removal;
mod render;
mod retained;
mod scan;
mod scoped;
mod seeding;
mod selective;
pub(crate) mod shown;
mod undeleted;
mod unmatched;
mod unsent;
mod usage;
mod walk;
pub use access::{MACOS_ASKING, MACOS_REFUSED, access_said, access_title, macos_asks_about};
pub use beneath::BeneathReport;
pub use conflicts::{
    CONFLICT, COPIED, ConflictSettled, ConflictText, ConflictedFile, ConflictsSettled, UNCOPIED,
};
pub(crate) use descent::{descent_broken, descent_shown, descents_broken_by_fill};
pub use detached::AWAY;
pub use drain::Drained;
pub(crate) use drain::{hold_unproven_edit, send_links_to_copy, untake_latest_save};
pub(crate) use first::waiting;
pub use first::{FirstSync, Synced};
pub(crate) use judge::hold_to_judge;
pub(crate) use met::refusals_met;
pub(crate) use paused::paused;
use pull::unproven;
pub use pull::{PullReport, copy_changed};
pub use removal::{Confirmed, Restored, WrittenBack};
pub use retained::{KeptDiscarded, KeptFile, KeptForgotten, NotForgotten};
mod health;
mod heard;
#[cfg(all(test, debug_assertions))]
mod probe;
pub mod registry;
pub mod settings;
pub(crate) mod settings_file;
mod status;
mod storage;
mod sync;
mod taking_back;
mod to_confirm;
mod turns;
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
pub use health::CopyReport;
pub use held::{HeldFile, Settle, Settled};
pub use hold::Hold;
pub use in_step::StepEvent;
pub use left::LeftChange;
pub use status::{FileStatus, FirstSyncStatus, Paused, StatusReport};
pub use storage::StorageCause;
#[cfg(unix)]
pub use storage::user_home;
pub use sync::{CaughtPull, Removal, SendReport, SyncReport, UNLISTED_REPORT_KEPT};
pub use to_confirm::{ConfirmKind, ToConfirm};
pub use turns::{Limited, Progress, Turn};
pub use undeleted::NOT_TRASHED;
pub use unmatched::{Unmatched, UnmatchedRemoved};
pub use unsent::{UnsentChange, UnsentChanges, UnsentFile};
pub use watch::{
    AddAgain, RETRY_MOST, WatchEnd, WatchError, WatchEvent, WatchPass, credential_refused_said,
    instance_changed_said, needs_adding_again, server_restored_said,
};
pub use watch_record::WatchRecord;
pub mod state;

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime};

use serde::Serialize;
use serde_json::{Map, Value};

use crate::directory::{Directory, Metadata, Mode, OFlags};
use crate::error::CoreError;
use crate::http::REQUEST_LIMIT;
use crate::model::{Draft, Edit, Item, ItemState, WriteKind};
use crate::{Core, Result, Server};
use marfa_rules::catalog::Catalog;
use std::io::{Read, Seek};

use crate::body::embed::bytes_of;
use crate::body::resolve::{Names, Resolver};
use disk::{Rows, in_state, joined, outside_reason, same_directory};
use edge_types::EdgeTypes;
use elsewhere::{Among, Look, Lost, Peers};
use embeds::ATTACHMENT_EDGE;
pub use fields::{ID_FIELD, Uncarried, VERSION_FIELD};
use lines::{BoundFiles, EdgeWork};
use lists::{Lists, in_package};
use marfa_rules::names::{name_of, title_of};
use marfa_rules::resolve::{FILE_TYPE, carries_frontmatter, is_document};
pub use placement::PLACEMENT_EDGE;
use placement::{beside, cleaned, path_of, suited};
use pull::{Departing, PullPlan};
pub use registry::{REGISTRY_ENV, Registered, Registry};
use scan::{Missing, Sweep};
use walk::{
    Captured, Met, Unchanged, WalkRoute, Walked, captured_identities, is_loop, same_birth,
    same_file, take_file, walk,
};

pub use settings::{FOLDER_TYPE, OutsideQuery, Settings};
pub use settings_file::SettingsFileReport;

pub const STATE_DIR: &str = ".marfa";

/// The window in which the other half of a rename can arrive.
pub const RENAME_GRACE: Duration = Duration::from_secs(5);

const KEPT_LOOK: Duration = Duration::from_secs(60);

pub const SETTINGS_FILE: &str = "folder.yaml";

fn near(limit: Option<usize>) -> usize {
    limit.unwrap_or(REQUEST_LIMIT).saturating_mul(9) / 10
}

const NOT_UTF8: &str = "it is not UTF-8 text; saved as UTF-8, it is sent";
const HOLDS_NUL: &str = "it holds a NUL byte, as UTF-16 text does, so it is not read as text; saved as UTF-8 with no NUL, it is sent";

/// UTF-8 holding no NUL, or why not: UTF-16 with no byte-order mark decodes
/// as UTF-8 where its letters are ASCII, each beside a NUL.
fn text_of(bytes: &[u8]) -> std::result::Result<&str, &'static str> {
    let text = std::str::from_utf8(bytes).map_err(|_| NOT_UTF8)?;
    if text.contains('\0') {
        return Err(HOLDS_NUL);
    }
    Ok(text)
}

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

fn named_by_its_file(item: &Item, catalog: &Catalog) -> bool {
    bytes_of(item, catalog).is_none() && !marfa_rules::folder::is_hidden(&item.r#type)
}

fn near_limit(key: &str, text: &str, limit: Option<usize>) -> Option<Flagged> {
    if !is_document(Path::new(key)) || text.len().saturating_mul(6) < near(limit) {
        return None;
    }
    let size = serde_json::to_string(text).map_or(text.len(), |sent| sent.len());
    let most = limit.unwrap_or(REQUEST_LIMIT);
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
        over_limit: false,
    })
}

pub struct Folder {
    root: PathBuf,
    root_dir: Directory,
    state_dir: Directory,
    store_mark: (u64, u64),
    unflushed: landing::Unflushed,
    writers: writers::Census,
    writer_wait: AtomicBool,
    folder: String,
    core: Core,
    key: std::sync::Mutex<Option<placement::KeyRead>>,
    unread_give_ways: std::sync::Mutex<HashMap<String, std::time::Instant>>,
    kept_looked: std::sync::Mutex<Option<std::time::Instant>>,
    // A pass met another folder that did not answer, so the watch looks again.
    unanswered_met: AtomicBool,
    released: std::sync::Mutex<std::collections::BTreeSet<String>>,
    permissions: std::sync::OnceLock<bool>,
    refused_renames: std::sync::Mutex<HashMap<String, (String, String)>>,
    barred: std::sync::Mutex<Option<Barred>>,
    health_status: std::sync::Mutex<Option<health::Computed>>,
    last_reads: std::sync::Mutex<HashMap<String, health::LastRead>>,
    inventory: std::sync::Mutex<Option<scoped::Inventory>>,
    every_addition: std::sync::atomic::AtomicBool,
    unwatched: std::sync::atomic::AtomicUsize,
    heard: std::sync::Mutex<heard::Heard>,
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
    /// The items of `trashed`, in its order.
    #[serde(skip)]
    pub trashed_items: Vec<String>,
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
    /// New files held back for confirmation, which `folders confirm --additions` sends.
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
    /// The limit a title lookup of the pass met, whose links then wait for the next scan.
    #[serde(skip)]
    pub limited: Option<Limited>,
    /// Whether the pass read the whole folder and journaled each bound file
    /// it found under no name in it.
    #[serde(skip)]
    pub swept: bool,
    /// Files whose item could not be told yet, because something could not be read.
    #[serde(skip)]
    pub unread: usize,
}

impl ScanReport {
    pub(super) fn absorb_quick(&mut self, quick: ScanReport) {
        self.created += quick.created;
        self.updated += quick.updated;
        self.renamed += quick.renamed;
        self.requeued += quick.requeued;
        self.moved_away += quick.moved_away;
        self.flagged = merged_flagged(&self.flagged, &quick.flagged);
    }

    pub(super) fn absorb_rescan(&mut self, later: ScanReport) {
        self.created += later.created;
        self.updated += later.updated;
        self.renamed += later.renamed;
        self.requeued += later.requeued;
        self.flagged = merged_flagged(&self.flagged, &later.flagged);
        self.held_outside = later.held_outside;
        self.paused_additions = later.paused_additions;
        self.unread = later.unread;
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Unsure {
    pub path: String,
    pub reason: String,
    /// The entry of `directories` that holds the file, where its place cannot be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub directory: Option<String>,
}

impl Unsure {
    fn held(path: impl Into<String>, held: &state::Unsure) -> Unsure {
        Unsure {
            directory: held.away.as_ref().map(|away| away.directory.clone()),
            ..Unsure::why(path, &held.reason)
        }
    }

    fn why(path: impl Into<String>, reason: impl Into<String>) -> Unsure {
        Unsure {
            path: path.into(),
            reason: reason.into(),
            directory: None,
        }
    }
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
    /// The hold is `Hold::OverLimit`: set from the kind, never read back from the words.
    #[serde(skip)]
    pub over_limit: bool,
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
            over_limit: false,
        }
    }

    fn of(path: &str, hold: &Hold) -> Flagged {
        let (flag, reason) = hold.shown();
        Flagged {
            path: path.to_string(),
            flag,
            reason,
            item: None,
            over_limit: matches!(hold, Hold::OverLimit(_)),
        }
    }
}

impl Folder {
    /// Adds the folder at `dir`, which need not exist. A refused or failed add
    /// takes back what it made and leaves what was there before, except that a
    /// refusal after the settings file is written leaves the one found there
    /// rewritten.
    ///
    /// Where another process holds the folder, asks it to let go and waits up
    /// to `HANDOVER_WAIT`.
    pub fn add(
        root: impl AsRef<Path>,
        folder: &str,
        server: Option<Server>,
        renew: Option<crate::http::Renew>,
    ) -> Result<Folder> {
        let server = server.ok_or(CoreError::NoServer)?;
        access::allowed(root.as_ref())?;
        let root = registry::named(root.as_ref())?;
        let mut made = made::Made::default();
        let added = Folder::admit(root, folder, server, renew, &mut made);
        if added.is_err() {
            made.take_back();
        }
        added
    }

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
            unanswered_met: std::sync::atomic::AtomicBool::new(false),
            released: std::sync::Mutex::default(),
            permissions: std::sync::OnceLock::new(),
            refused_renames: std::sync::Mutex::new(HashMap::new()),
            barred: std::sync::Mutex::new(None),
            health_status: std::sync::Mutex::new(None),
            last_reads: std::sync::Mutex::default(),
            inventory: std::sync::Mutex::default(),
            every_addition: std::sync::atomic::AtomicBool::new(false),
            unwatched: std::sync::atomic::AtomicUsize::new(0),
            heard: Default::default(),
            replaced: None,
        };
        let row = added.row_on_server()?;
        {
            let catalog = added.core.http()?.catalog()?;
            let conn = added.core.conn()?;
            crate::store::replace_catalog(&conn, &catalog)?;
            Settings::of_wire(&row.item)?.check_types(&crate::catalog::load(&conn)?)?;
        }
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
        if fresh {
            added.wait_for_confirmation()?;
        }
        if let settings_file::Wrote::Failed(reason) =
            added.write_settings_file(&row.item.properties, row.item.version, None)?
        {
            return Err(CoreError::Store(reason));
        }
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
        if away::refuses(away::Seen::opened(&root_dir, &state_dir, store)) {
            return Err(not_a_folder(&root));
        }
        let lock = match wait {
            None => Core::claim_directory(&state_dir)?,
            Some(wait) => {
                let lock = handover::claim_asking(&state_dir, &root, wait, false)?;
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
        {
            let mut conn = core.conn()?;
            let tx = conn.transaction()?;
            crate::store::restored::mark_part_way(&tx)?;
            tx.commit()?;
        }
        let opened = Folder {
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
            unanswered_met: std::sync::atomic::AtomicBool::new(false),
            released: std::sync::Mutex::default(),
            permissions: std::sync::OnceLock::new(),
            refused_renames: std::sync::Mutex::new(HashMap::new()),
            barred: std::sync::Mutex::new(None),
            health_status: std::sync::Mutex::new(None),
            last_reads: std::sync::Mutex::default(),
            inventory: std::sync::Mutex::default(),
            every_addition: std::sync::atomic::AtomicBool::new(false),
            unwatched: std::sync::atomic::AtomicUsize::new(0),
            heard: Default::default(),
            replaced,
        };
        opened.seed_unseeded()?;
        Ok(opened)
    }

    /// Why the store this open found was refused, where the open replaced it.
    pub fn replaced_store(&self) -> Option<&str> {
        self.replaced.as_deref()
    }

    /// Reads the store without claiming it, so it answers beside a running
    /// watch and never keeps one from starting.
    pub fn status_of(root: impl AsRef<Path>) -> Result<StatusReport> {
        let folder = Folder::reading(root.as_ref())?;
        folder.refuse_if_restored()?;
        let mut report = folder.status()?;
        report.sync_paused = folder.is_paused()?;
        report.unavailable = heard::unavailable(&*folder.core.conn()?)?;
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
            unanswered_met: std::sync::atomic::AtomicBool::new(false),
            released: std::sync::Mutex::default(),
            permissions: std::sync::OnceLock::new(),
            refused_renames: std::sync::Mutex::new(HashMap::new()),
            barred: std::sync::Mutex::new(None),
            health_status: std::sync::Mutex::new(None),
            last_reads: std::sync::Mutex::default(),
            inventory: std::sync::Mutex::default(),
            every_addition: std::sync::atomic::AtomicBool::new(false),
            unwatched: std::sync::atomic::AtomicUsize::new(0),
            heard: Default::default(),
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

    /// Leaves the folder's files; refused while writes wait or the folder has the only copy of a change, unless the first
    /// sync still waits to be confirmed, the folder's server was rolled back,
    /// or another instance answered at its server, which no write from it can
    /// reach, and its server does not now answer as the copy's own instance.
    ///
    /// Answers the writes that waited unsent there, the files that hold
    /// changes the server never received, and what became of the copy's
    /// status report on the server, which is asked to drop it.
    pub fn remove(self) -> Result<(UnsentChanges, CopyReport)> {
        let waiting = if self.awaiting_confirmation()? {
            Vec::new()
        } else {
            crate::store::queued_writes(&*self.core.conn()?)?
                .into_iter()
                .filter(state::unsent)
                .collect()
        };
        let stopped = if self.is_restored()? {
            Some(AddAgain::ServerRestored)
        } else if self.another_instance_answers()? {
            Some(AddAgain::InstanceChanged)
        } else {
            None
        };
        let unsent = if let Some(why) = stopped {
            UnsentChanges {
                writes: waiting.len(),
                files: self.unsent_files(&waiting)?,
                why: Some(why),
            }
        } else {
            let left = match self.awaiting_confirmation()? {
                true => Vec::new(),
                false => self.left_changes()?,
            };
            if !waiting.is_empty() || !left.is_empty() {
                let mut said = vec![self.still_holds(&waiting, &left)];
                let mut held = self.conflict_flags()?;
                held.retain(|file| {
                    left.iter()
                        .all(|left| file.item.as_ref() != Some(&left.item))
                });
                for file in held {
                    said.push(format!("{} is held: {}", file.path, file.reason));
                }
                said.extend(left.iter().map(LeftChange::said));
                return Err(CoreError::Invalid(said.join(". ")));
            }
            UnsentChanges::default()
        };
        if let Some(registry) = Registry::located() {
            registry.unregister(&self.root, elsewhere::listed_store(&self.core).as_deref())?;
        }
        self.refuse_if_gone()?;
        let report = self.withdraw_report(stopped == Some(AddAgain::InstanceChanged));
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
        Ok((unsent, report))
    }

    fn still_holds(&self, waiting: &[crate::model::QueuedWrite], left: &[LeftChange]) -> String {
        let pushed = waiting.iter().filter(|row| {
            conflicts::stands_off(row).is_none() && left.iter().all(|left| left.write.id != row.id)
        });
        let root = self.root.display();
        match pushed.count() {
            0 => {
                format!(
                    "{root} holds changes that no push sends, and removing it now would lose them"
                )
            }
            count => format!(
                "{root} has {count} write(s) not yet sent; push it first, or they are lost with the folder"
            ),
        }
    }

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
                let message = match http.current_key()? {
                    Some(key) if !placement::reads(&key, FOLDER_TYPE) => {
                        return Err(cannot_read(gone));
                    }
                    Some(_) => format!(
                        "the server holds no folder {}; `folders create` makes one",
                        self.folder
                    ),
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
        self.refuse_while_stopped()?;
        self.hydrate_until(&crate::NEVER_STOPPED)
    }

    fn hydrate_until(&self, stop: &AtomicBool) -> Result<crate::model::HydrateReport> {
        self.refuse_if_restored()?;
        self.hearing_read(|| self.hydrating(stop))
            .map_err(|error| self.stopped_if_rolled_back(error))
    }

    fn hydrating(&self, stop: &AtomicBool) -> Result<crate::model::HydrateReport> {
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

    fn resume_until(&self, stop: &AtomicBool) -> Result<Option<crate::model::HydrateReport>> {
        self.refuse_if_restored()?;
        if crate::store::hydrated(&*self.core.conn()?)? && !self.slice_moved()? {
            return Ok(None);
        }
        self.hydrate_until(stop).map(Some)
    }

    pub(super) fn refill_due(&self) -> Result<bool> {
        Ok(self.settings().is_ok()
            && crate::store::hydrated(&*self.core.conn()?)?
            && self.slice_moved()?)
    }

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
        self.refuse_if_restored()?;
        self.seed_unseeded()?;
        match self
            .hearing_read(|| self.core.catch_up())
            .map_err(|error| self.stopped_if_rolled_back(error))
        {
            Ok(report) if self.slice_moved()? => Ok(CaughtUp {
                caught_up: Some(report),
                hydrated: Some(self.hydrate()?),
            }),
            Ok(report) => Ok(CaughtUp {
                caught_up: Some(report),
                hydrated: None,
            }),
            Err(error @ CoreError::CopyExpired { .. }) if needs_adding_again(&error) => Err(error),
            Err(CoreError::CopyExpired { .. }) => Ok(CaughtUp {
                caught_up: None,
                hydrated: Some(self.hydrate()?),
            }),
            Err(error) => Err(error),
        }
    }

    pub(super) fn behind_own_write(&self) -> Result<bool> {
        crate::store::restored::behind_own_write(&*self.core.conn()?)
    }

    /// Catches up where the copy is behind a write of this folder that the server answered, or no catch-up has brought a conflicted copy, which a file's next save can be an edit of. Answers whether it did.
    pub(super) fn read_own_writes(&self) -> Result<bool> {
        if !self.behind_own_write()?
            && !crate::store::restored::conflicted_copy_unread(&*self.core.conn()?, None)?
        {
            return Ok(false);
        }
        match self.catch_up() {
            Ok(_) => Ok(true),
            Err(CoreError::NoServer) => self.refuse_while_unread().map(|()| false),
            Err(error) => Err(error),
        }
    }

    /// `folder-setup/own-write-unread`
    fn refuse_while_unread(&self) -> Result<()> {
        if self.behind_own_write()? {
            return Err(CoreError::StreamIncomplete {
                reason: crate::store::restored::OWN_WRITE_UNREAD.into(),
                server: None,
            });
        }
        Ok(())
    }

    fn walked(&self, lists: &Lists) -> Walked {
        let mut walked = Walked::default();
        walk(&self.root, &self.root, &self.root_dir, lists, &mut walked);
        walked.files.sort();
        let Some(all) = lists.entering_all() else {
            walked.kept_everywhere = !walked.incomplete();
            return walked;
        };
        // Only a walk finds a file set aside once its directory moved, wherever it went.
        if self.aside_astray().unwrap_or(true) {
            let mut wide = Walked::default();
            walk(&self.root, &self.root, &self.root_dir, &all, &mut wide);
            walked.kept_everywhere = !wide.incomplete();
            walked.kept = wide.kept;
        }
        walked
    }

    fn reaches(&self, lists: &Lists, path: &str) -> bool {
        lists.takes(path) && !in_nested_folder(&self.root_dir, path)
    }

    fn writes_at(&self, lists: &Lists, path: &str) -> bool {
        self.not_writing_at(lists, path).is_none()
    }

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

    fn barred_on_disk(&self, path: &str) -> Option<&'static str> {
        #[cfg(test)]
        test_support::DISK_LOOKS.with(|looks| looks.set(looks.get() + 1));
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

    fn still_barred(&self, barred: &Barred) -> bool {
        barred
            .iter()
            .all(|(path, why)| self.barred_on_disk(path) == Some(*why))
    }
}

const LEADS_OUT: &str = "the path leads out of the folder";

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

fn reached(dir: &Path) -> Result<PathBuf> {
    access::allowed(dir)?;
    match registry::reach(dir)? {
        registry::Reached::Listed(entry) => match registry::linked_listing(&entry.dir) {
            Some(refused) => Err(refused),
            None => Ok(entry.dir),
        },
        registry::Reached::Unlisted(root) => Ok(root),
    }
}

fn not_a_folder(root: &Path) -> CoreError {
    registry::named(root).err().unwrap_or_else(|| {
        CoreError::Invalid(format!(
            "{} is not a folder; `folders add` makes one",
            root.display()
        ))
    })
}

fn working(core: Core) -> Result<Core> {
    core.lock.refuse_unless_writer()?;
    Ok(core)
}

#[cfg(unix)]
fn device(directory: &Directory) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    let metadata = directory.metadata().ok()?;
    #[cfg(test)]
    if let Some((at, _)) = foreign_volume(directory) {
        return Some(metadata.dev() ^ (at + 1));
    }
    Some(metadata.dev())
}

#[cfg(not(unix))]
fn device(_: &Directory) -> Option<u64> {
    None
}

#[cfg(all(test, unix))]
thread_local! {
    static FOREIGN_VOLUMES: std::cell::RefCell<Vec<(u64, String)>> = const { std::cell::RefCell::new(Vec::new()) };
}

// The volume a test says `directory` is on, and its place among them: that of the nearest directory above it named so.
#[cfg(all(test, unix))]
fn foreign_volume(directory: &Directory) -> Option<(u64, String)> {
    use std::os::unix::fs::MetadataExt;
    let foreign = FOREIGN_VOLUMES.with(|foreign| foreign.borrow().clone());
    let mut directory = directory.clone();
    let mut inode = directory.metadata().ok()?.ino();
    while !foreign.is_empty() {
        if let Some(at) = foreign.iter().position(|(top, _)| *top == inode) {
            return Some((at as u64, foreign[at].1.clone()));
        }
        directory = directory.up().ok()?;
        let above = directory.metadata().ok()?.ino();
        if above == inode {
            break;
        }
        inode = above;
    }
    None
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

impl Folder {
    fn root_gone(&self) -> Option<String> {
        let unavailable = |path: &Path, error: std::io::Error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                format!(
                    "{} cannot be found, so nothing in the folder is read or written; restore the original directory and state to resume",
                    path.display()
                )
            } else if let Some(withheld) = access::unwatched(&self.root) {
                withheld.message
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

    fn refuse_if_gone(&self) -> Result<()> {
        match self.root_gone() {
            Some(gone) => Err(CoreError::Invalid(gone)),
            None => Ok(()),
        }
    }
}

fn whole_edge_types(settings: &Settings, edge_types: &EdgeTypes, catalog: &Catalog) -> Vec<String> {
    let mut whole = edge_types.written_from_to();
    if settings.query.beneath.is_some() {
        whole.push(crate::filter::PARENT_OF.into());
    }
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
                over_limit: false,
            });
        }
    }
    kept
}

#[derive(Default)]
struct Carriers {
    by_mark: HashMap<String, String>,
    by_id: HashMap<String, Vec<String>>,
    at: HashMap<String, (Option<String>, Option<String>)>,
    /// The item each recorded identity is of.
    owners: HashMap<String, String>,
}

struct Carrying<'a> {
    key: &'a str,
    identity: Option<&'a str>,
}

struct Wanted<'a> {
    item_id: &'a str,
    identity: Option<&'a str>,
    home: &'a str,
    carrier: Option<&'a str>,
}

impl<'a> From<&'a state::Bound> for Wanted<'a> {
    fn from(bound: &'a state::Bound) -> Wanted<'a> {
        Wanted {
            item_id: &bound.item_id,
            identity: bound.identity.as_deref(),
            home: &bound.path,
            carrier: None,
        }
    }
}

impl<'a> From<&'a state::Carried> for Wanted<'a> {
    fn from(carried: &'a state::Carried) -> Wanted<'a> {
        Wanted {
            item_id: carried.item_id(),
            identity: carried.identity(),
            home: &carried.home,
            carrier: Some(carried.carrier()),
        }
    }
}

impl Carriers {
    fn of<'a>(
        walked: &Walked,
        owners: HashMap<String, String>,
        files: impl IntoIterator<Item = (&'a Path, &'a str, bool)>,
    ) -> std::result::Result<Carriers, (String, std::io::Error)> {
        let mut carriers = Carriers {
            owners,
            ..Carriers::default()
        };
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

    fn carrying<'a>(&self, wanted: impl Into<Wanted<'a>>) -> Option<Carrying<'_>> {
        let wanted = wanted.into();
        let carries = |key: &&String| !backup_of(wanted.home, key);
        let found = wanted
            .identity
            .and_then(|mark| self.by_mark.get(mark))
            .filter(carries)
            .or_else(|| {
                self.by_id
                    .get(wanted.item_id)
                    .and_then(|keys| keys.iter().find(carries))
            });
        let key = match found {
            Some(key) => key,
            None => {
                let (key, (mark, id)) = self.at.get_key_value(wanted.carrier?)?;
                let owner = mark.as_ref().and_then(|mark| self.owners.get(mark));
                if !carries(&key)
                    || id
                        .iter()
                        .chain(owner)
                        .any(|item_id| item_id != wanted.item_id)
                {
                    return None;
                }
                key
            }
        };
        Some(Carrying {
            key,
            identity: self.at.get(key).and_then(|(mark, _)| mark.as_deref()),
        })
    }
}

fn backup_of(bound: &str, key: &str) -> bool {
    key.strip_prefix(bound)
        .is_some_and(|suffix| !suffix.is_empty() && !suffix.contains('/'))
}

struct Scanned {
    key: String,
    path: PathBuf,
    text: String,
    hash: String,
    mark: Option<String>,
    volume: state::Volume,
    linked: bool,
    born: Option<u128>,
    id: Option<String>,
    line: Option<i64>,
    unreadable: Option<String>,
    deferred: bool,
    source: Option<Vec<u8>>,
    executable: Option<bool>,
    folded: bool,
}

struct Retitle {
    r#type: String,
    field: String,
    title: String,
    held: Option<Value>,
    // The file's name showed the title the item holds.
    shown: bool,
    version: i64,
}

impl Retitle {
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
            volume: captured.map_or(state::Volume::Unrecorded, |captured| {
                captured.volume.clone()
            }),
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

    fn recorded_mark(&self) -> Option<String> {
        self.mark.clone().filter(|_| !self.linked)
    }

    fn document(&self) -> document::Document {
        #[cfg(test)]
        test_support::DOCUMENTS_READ.with(|read| read.set(read.get() + 1));
        if is_document(&self.path) {
            document_of(&self.path, &self.text)
        } else {
            document::read_body(&String::from_utf8_lossy(
                self.source.as_deref().unwrap_or_default(),
            ))
        }
    }
}

fn document_of(path: &Path, text: &str) -> document::Document {
    if carries_frontmatter(path) {
        document::read(text)
    } else {
        document::read_body(text)
    }
}

type Waiting = HashMap<usize, String>;

impl Folder {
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

    fn edge_work(
        &self,
        file: &Scanned,
        item_id: &str,
        bound: Option<&state::Bound>,
    ) -> Result<EdgeWork> {
        let document = file.document();
        let conn = self.core.conn()?;
        let record = shown::shown(&conn, item_id)?;
        drop(conn);
        let (had_lines, shown, names_original) = lines_shown(bound, file, record.as_ref());
        Ok(EdgeWork {
            part: lines::Part::Whole,
            path: file.key.clone(),
            item_id: item_id.to_string(),
            unchanged: false,
            links: document.links,
            front: document.front,
            had_links: bound.map(|bound| bound.links.clone()).unwrap_or_default(),
            had_embeds: bound.map(|bound| bound.embeds.clone()).unwrap_or_default(),
            had_unattached: bound
                .map(|bound| bound.writes.unattached.clone())
                .unwrap_or_default(),
            had_lines,
            had_front: bound
                .filter(|bound| {
                    !names_original
                        && !bound.writes.edges_due()
                        && bound.held.as_ref().is_none_or(Hold::links)
                })
                .and_then(|bound| bound.presentation.as_ref())
                .map(|shown| shown.front().clone()),
            held: bound
                .and_then(|bound| bound.held.as_ref())
                .map(ToString::to_string)
                .unwrap_or_default(),
            ask_again: bound
                .into_iter()
                .flat_map(|bound| &bound.writes.refused)
                .filter_map(|refused| match &refused.change {
                    state::Change::Edge { line, shown: true } => Some(line.clone()),
                    _ => None,
                })
                .collect(),
            shown,
            names_original,
            embeds: Vec::new(),
            refused_lookups: BTreeMap::new(),
        })
    }

    fn bind_held(
        &self,
        file: &Scanned,
        item_id: &str,
        bound: Option<&state::Bound>,
        held: Hold,
        named: Option<&(String, Option<Value>)>,
    ) -> Result<()> {
        self.recording(|tx| Self::bind_held_in(tx, file, item_id, bound, held, named))
    }

    fn bind_held_in(
        tx: &rusqlite::Connection,
        file: &Scanned,
        item_id: &str,
        bound: Option<&state::Bound>,
        held: Hold,
        named: Option<&(String, Option<Value>)>,
    ) -> Result<()> {
        let links = bound.map(|bound| bound.links.clone()).unwrap_or_default();
        let embeds = bound.map(|bound| bound.embeds.clone()).unwrap_or_default();
        let lines = bound.map(|bound| bound.lines.clone()).unwrap_or_default();
        let mut writes = bound.map(|bound| bound.writes.clone()).unwrap_or_default();
        writes.save += i64::from(bound.is_none_or(|bound| !bound.took(&file.hash)));
        let kept = Kept {
            edit_line: bound.and_then(|bound| bound.edit_line),
            tags: None,
            held: Some(held),
            writes,
            named: named.cloned(),
            body: None,
            bytes: false,
            blob: bound.and_then(|bound| bound.blob.clone()),
            bases: bound.map(|bound| bound.bases.clone()),
        };
        Self::bind_in(tx, file, item_id, (links, embeds), lines, kept)
    }

    fn follows_title(&self, path: &str, was: Option<&str>, title: &str) -> bool {
        let name = name_of(path);
        !title.trim().is_empty()
            && !names::in_step(name, title)
            && was.is_none_or(|was| was.trim().is_empty() || names::in_step(name, was))
    }
}

// folder-documents/old-buffer-edges
fn lines_shown(
    bound: Option<&state::Bound>,
    file: &Scanned,
    record: Option<&shown::Shown>,
) -> (Vec<state::Line>, lines::Shown, bool) {
    let original = bound
        .and_then(|bound| bound.bases.copy_of.as_deref())
        .filter(|original| file.id.as_deref() == Some(*original));
    let had = || bound.map(|bound| bound.lines.clone()).unwrap_or_default();
    let snapshot = record.and_then(|record| record.original.as_ref());
    let proven = snapshot.filter(|snapshot| snapshot.at(file.line).is_some());
    let (base, had) = match (original, proven) {
        (Some(_), Some(shown)) => (Some(shown), shown.lines().to_vec()),
        // folder-files/unproven-copy-link-kept
        (Some(original), None) => (None, {
            let mut had = had();
            had.retain(|line| {
                !(line.edge_type == crate::CONFLICTED_COPY_EDGE
                    && line.end == marfa_rules::catalog::End::From
                    && line.other == original)
            });
            had
        }),
        (None, _) => match record.and_then(|record| record.edges.as_ref()) {
            None if bound.is_none() => return (Vec::new(), lines::Shown::new_file(), false),
            edges => (edges, had()),
        },
    };
    // folder-files/unproven-adds-taken-out, folder-files/unproven-copy-lines-taken-out
    let (dropped, taken_from_copy) = match (base, original) {
        (Some(base), None) => (base.dropped().clone(), BTreeSet::new()),
        (_, Some(_)) => (
            snapshot
                .map(|snapshot| snapshot.dropped().clone())
                .unwrap_or_default(),
            record
                .and_then(|record| record.edges.as_ref())
                .filter(|_| bound.is_some_and(|bound| !bound.bases.edges_due))
                .map(|own| own.dropped().clone())
                .unwrap_or_default(),
        ),
        (None, None) => (BTreeSet::new(), BTreeSet::new()),
    };
    let shown = lines::Shown {
        moved: base.and_then(|base| base.at(file.line)).cloned(),
        dropped,
        taken_from_copy,
        unproven: lines::Unsent::of(file.line, base.map(shown::EdgeRecord::line)),
        adds_only: original.is_some(),
    };
    (had, shown, original.is_some())
}

fn over_limit_held(reason: &str, refusal: Option<&crate::model::Refusal>) -> Option<Hold> {
    refusal?.request_limit?;
    Some(Hold::over_limit(reason))
}

fn local_refusal_reason(error: &CoreError) -> String {
    format!("{}{error}", hold::LOCAL_REFUSAL)
}

fn copy_refused(refused: &state::Refused) -> bool {
    refused.write.is_none()
}

fn local_admission_refusal(error: &CoreError) -> bool {
    matches!(error, CoreError::Validation {code, ..}
        if matches!(code.as_str(), "invalid_properties" | "validation_error"
            | "edge_constraint_violation" | "edge_cycle" | crate::model::OVER_REQUEST_LIMIT))
        || matches!(error, CoreError::NotFound {code, ..} if code == "item_not_found")
        || matches!(error, CoreError::UnknownType { .. })
}

/// Whether only a trash or a purge out at the server refused the write.
fn removal_holds(error: &CoreError) -> bool {
    matches!(error, CoreError::Validation { code, server: None, .. }
        if code == crate::store::ITEM_BEING_REMOVED)
}

fn held_by_removal(refused: &state::Refused) -> bool {
    copy_refused(refused) && refused.code.as_deref() == Some(crate::store::ITEM_BEING_REMOVED)
}

fn state_conflict(error: &CoreError) -> bool {
    matches!(error, CoreError::Validation { code, server: None, .. } if code == "state_conflict")
}

fn held_until_reread(bound: &state::Bound) -> bool {
    bound
        .held
        .as_ref()
        .is_some_and(|held| held.local_refusal() || matches!(held, Hold::Unreadable(_)))
}

fn waited_on(bound: &state::Bound) -> Vec<String> {
    bound
        .writes
        .queued
        .iter()
        .map(|queued| queued.id.clone())
        .collect()
}

enum Tags {
    Own(shown::TagRecord),
    Original(shown::TagRecord),
}

#[derive(Default)]
struct Kept {
    edit_line: Option<i64>,
    // folder-documents/old-buffer-tags: the item's tag record, or what a copy keeps of its original's, kept in the binding's transaction.
    tags: Option<Tags>,
    held: Option<Hold>,
    writes: state::Writes,
    named: Option<(String, Option<Value>)>,
    // What the record says of a body whose bytes did not change, which a pull compares with what they say now.
    body: Option<String>,
    bytes: bool,
    blob: Option<String>,
    /// None for a new binding.
    bases: Option<bases::Bases>,
}

fn blank(value: &Value) -> bool {
    value.is_null() || value.as_str().is_some_and(|text| text.trim().is_empty())
}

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

fn line_of(front: &Map<String, Value>) -> Option<i64> {
    version_named(front.get(VERSION_FIELD)?)
}

fn version_named(line: &Value) -> Option<i64> {
    let number = match line {
        Value::String(text) => text.trim().parse::<f64>().ok()?,
        other => other.as_f64()?,
    };
    (number.fract() == 0.0 && number >= 1.0 && number <= i64::MAX as f64).then_some(number as i64)
}

/// `hydrated` where the log had aged past the cursor or the settings ask for
/// another slice.
#[derive(Debug, Clone, Serialize)]
pub struct CaughtUp {
    pub caught_up: Option<crate::model::CatchUpReport>,
    pub hydrated: Option<crate::model::HydrateReport>,
}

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
    // Renamed back: a stopped scan had written the other name into the line.
    let back = typed == title_of(&bound.path) && shown == Some(retitle.title.as_str());
    (shown != Some(typed) && !typed.trim().is_empty() && typed != retitle.title && !back)
        .then(|| typed.to_string())
}

#[cfg(test)]
mod addition_tests;
#[cfg(test)]
mod answered_tests;
#[cfg(test)]
mod carried_tests;
#[cfg(test)]
mod descent_tests;
#[cfg(all(test, unix))]
mod detached_tests;
#[cfg(all(test, unix))]
mod displaced_tests;
#[cfg(test)]
mod edge_refusal_tests;
#[cfg(test)]
mod embed_tests;
#[cfg(test)]
mod file_item_tests;
#[cfg(test)]
mod first_sync_tests;
#[cfg(all(test, unix))]
mod forget_tests;
#[cfg(test)]
mod form_tests;
#[cfg(test)]
mod found_render_tests;
#[cfg(test)]
mod full_pull_reads_tests;
#[cfg(all(test, unix))]
mod gone_peer_tests;
#[cfg(test)]
mod held_links_tests;
#[cfg(test)]
mod held_tests;
#[cfg(test)]
mod hold_tests;
#[cfg(all(test, unix, debug_assertions))]
mod hung_peer_tests;
#[cfg(test)]
mod item_record_tests;
#[cfg(test)]
mod judge_tests;
#[cfg(test)]
mod judged_in_watch_tests;
#[cfg(test)]
mod kept_lines_tests;
#[cfg(test)]
mod late_embed_tests;

#[cfg(test)]
mod kept_move_tests;
#[cfg(test)]
mod left_tests;
#[cfg(test)]
mod moved_refused_tests;
#[cfg(test)]
mod moved_save_tests;
#[cfg(test)]
mod narrow_pull_tests;
#[cfg(test)]
mod new_file_tests;
#[cfg(test)]
mod no_server_tests;
#[cfg(test)]
mod none_free_tests;
#[cfg(test)]
mod old_buffer_model_tests;
#[cfg(test)]
mod old_buffer_tests;
#[cfg(test)]
mod open_tests;
#[cfg(all(test, unix))]
mod outside_tests;
#[cfg(test)]
mod placed_picture_tests;
#[cfg(test)]
mod pull_write_tests;
#[cfg(all(test, debug_assertions))]
mod put_back_tests;
#[cfg(test)]
mod quiet_watch_tests;
#[cfg(test)]
mod reclaim_tests;
#[cfg(test)]
mod record_tests;
#[cfg(test)]
mod refused_edge_tests;
#[cfg(test)]
mod relink_tests;
#[cfg(test)]
mod removal_hold_tests;
#[cfg(test)]
mod removal_wait_tests;
#[cfg(test)]
mod removed_tests;
#[cfg(test)]
mod respelled_tests;
#[cfg(test)]
mod same_name_tests;
#[cfg(test)]
mod scoped_pass_tests;
#[cfg(test)]
mod sweep_tests;
#[cfg(test)]
mod test_support;
#[cfg(all(test, unix))]
mod upgraded_tests;
#[cfg(test)]
mod walk_tests;
