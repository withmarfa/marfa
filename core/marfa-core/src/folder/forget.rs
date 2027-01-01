use std::fmt::Display;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rusqlite::Connection;
use serde::Serialize;

use super::elsewhere::{META_OTHERS, META_STORE};
use super::held::HeldFile;
use super::registry::{self, Registered, Registry};
use super::{Folder, STATE_DIR, admitted_root, handover, settings_file, state};
use crate::directory::Directory;
use crate::{Core, CoreError, Result, store};

/// The folders on this computer that remember a directory, or hold a delete
/// that waits on it, as read once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Remembered {
    /// The directory, made absolute as a folder records it.
    pub dir: PathBuf,
    /// Whether the registry lists it too. Every folder finds it again at its
    /// next pass, so a forget changes nothing until it is removed.
    pub listed: bool,
    pub folders: Vec<Remembering>,
    /// Listed folders whose memory could not be read, each with why.
    pub not_read: Vec<NotRead>,
    /// Directories remembered, or waited on by a held delete, that differ from
    /// `dir` only in case. They are not forgotten.
    pub alike: Vec<PathBuf>,
}

/// A listed folder that remembers the directory or holds a delete that waits
/// on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Remembering {
    pub dir: PathBuf,
    pub folder: String,
    /// The store read, which the forget finds again before it writes. It is
    /// opaque: compare it for equality and do not parse it.
    #[serde(skip)]
    pub store: String,
    /// Its held deletes that wait on the directory.
    pub held: Vec<WaitingHold>,
}

/// A held delete that waits on the directory being forgotten.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WaitingHold {
    #[serde(flatten)]
    pub file: HeldFile,
    /// The other directories it waits on, which keep it held once the
    /// directory is forgotten. Where there are none, the forget releases it
    /// and the folder's next pass decides it again; where there are some, the
    /// forget never releases it.
    pub still_waits_on: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NotRead {
    pub dir: PathBuf,
    pub reason: String,
}

/// What forgetting a directory changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Forgotten {
    pub dir: PathBuf,
    pub listed: bool,
    pub forgotten: Vec<ForgottenIn>,
    /// Folders left as they were, each with why: those not read when shown,
    /// and those not changed because the directory is listed or occupied, or
    /// their store could not be claimed, was not the one shown or moved.
    pub not_changed: Vec<NotRead>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ForgottenIn {
    pub dir: PathBuf,
    pub folder: String,
    /// Paths of its held deletes no longer held, which its next pass decides.
    pub released: Vec<String>,
    /// Its held deletes that waited on the directory and still wait on
    /// others.
    pub still_held: Vec<StillHeld>,
    /// Paths of its held deletes shown as staying held that wait on nothing
    /// else by now. They stay held, still waiting on the directory, for a
    /// new preview to show as released or for `folders held` to settle.
    pub not_released: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StillHeld {
    pub path: String,
    pub still_waits_on: Vec<PathBuf>,
}

impl Folder {
    /// Which listed folders remember `dir` or hold a delete that waits on it,
    /// and what each held delete still waits on once `dir` is forgotten. Reads
    /// only. `dir` is matched as spelled, never through the file system. Unless
    /// the registry lists `dir`, refused where anything but an empty directory stands.
    pub fn remembering(dir: impl AsRef<Path>) -> Result<Remembered> {
        let dir: PathBuf = registry::absolute(dir.as_ref()).components().collect();
        let entries = listed()?;
        let listed = entries.iter().any(|entry| entry.dir == dir);
        if !listed {
            nothing_stands(&dir)?;
        }
        Ok(Folder::remembered_by(dir, listed, entries))
    }

    pub(super) fn remembered_by(
        dir: PathBuf,
        listed: bool,
        entries: Vec<Registered>,
    ) -> Remembered {
        let mut shown = Remembered {
            dir,
            listed,
            folders: Vec::new(),
            not_read: Vec::new(),
            alike: Vec::new(),
        };
        for entry in entries {
            if entry.dir == shown.dir || entry.root.is_some() && registry::gone(&entry) {
                continue;
            }
            let (asked, target) = (entry.clone(), shown.dir.clone());
            let read = super::bounded::look(&entry.dir, move || read(&asked, &target, listed))
                .unwrap_or_else(|| Err(UNANSWERED.into()));
            match read {
                Ok((remembering, alike)) => {
                    shown.folders.extend(remembering);
                    for dir in alike {
                        if !shown.alike.contains(&dir) {
                            shown.alike.push(dir);
                        }
                    }
                }
                Err(reason) => shown.not_read.push(NotRead {
                    dir: entry.dir,
                    reason,
                }),
            }
        }
        shown
    }

    // folder-files/removed-folder-dropped
    pub(super) fn stop_counting(dir: &Path, wait: Duration) -> Remembered {
        let mut counting = Folder::remembered_by(dir.to_path_buf(), false, registry::listing());
        let (folders, left) = (&mut counting.folders, &mut counting.not_read);
        let path = dir.display().to_string();
        let mark = |tx: &Connection, _: &[Registered]| -> Result<std::result::Result<(), Left>> {
            let mut removed = state::list(tx, state::REMOVED_FOLDERS)?;
            if !removed.contains(&path) && remembered_in(tx)?.iter().any(|other| other.dir == dir) {
                removed.push(path.clone());
            }
            Ok(Ok(state::set_list(tx, state::REMOVED_FOLDERS, &removed)?))
        };
        // Asked before any folder is claimed: a claim stops its watch.
        let stands = left_by_removal(dir);
        folders.retain(|holder| {
            let marked = if stands {
                change_in(holder, dir, wait, mark)
            } else {
                Err("no directory with files in it can be read there".into())
            };
            let Err(why) = marked else { return true };
            left.push(NotRead {
                dir: holder.dir.clone(),
                reason: why.reason(dir),
            });
            false
        });
        counting
    }

    /// Forgets the directory in each folder `shown` names and releases the held
    /// deletes it showed as released. A folder is changed only if what was
    /// shown still holds when it is read again; otherwise it is named in
    /// `not_changed`.
    ///
    /// A `shown` that names no folder is refused. A watch holding a folder lets
    /// it go while this runs.
    pub fn forget_remembered(shown: &Remembered) -> Result<Forgotten> {
        Folder::forget_waiting(shown, handover::HANDOVER_WAIT)
    }

    pub(super) fn forget_waiting(shown: &Remembered, wait: Duration) -> Result<Forgotten> {
        let listed = listed()?.iter().any(|entry| entry.dir == shown.dir);
        let standing = if listed { None } else { occupied(&shown.dir) };
        if let Some(what) = &standing
            && shown.folders.is_empty()
            && shown.not_read.is_empty()
        {
            return Err(refusal(&shown.dir, what));
        }
        let mut done = Forgotten {
            dir: shown.dir.clone(),
            listed,
            forgotten: Vec::new(),
            not_changed: shown.not_read.clone(),
        };
        for holder in &shown.folders {
            let changed = if done.listed {
                Err(Left::Listed)
            } else if let Some(what) = &standing {
                Err(Left::Because(occupied_reason(&shown.dir, what)))
            } else if shown.listed {
                Err(Left::ShownListed)
            } else {
                forget_in(holder, &shown.dir, wait)
            };
            match changed {
                Ok(changed) => done.forgotten.push(ForgottenIn {
                    dir: holder.dir.clone(),
                    folder: holder.folder.clone(),
                    released: changed.released,
                    still_held: changed.still_held,
                    not_released: changed.not_released,
                }),
                Err(left) => {
                    done.listed |= matches!(left, Left::Listed);
                    done.not_changed.push(NotRead {
                        dir: holder.dir.clone(),
                        reason: left.reason(&shown.dir),
                    });
                }
            }
        }
        Ok(done)
    }
}

fn nothing_stands(dir: &Path) -> Result<()> {
    match occupied(dir) {
        None => Ok(()),
        Some(what) => Err(refusal(dir, &what)),
    }
}

fn refusal(dir: &Path, what: &str) -> CoreError {
    CoreError::Invalid(format!(
        "{} {what}, so it may still be the folder or hold a file moved into it, and nothing was forgotten; unmount its volume, or remove what is there or make it readable, then forget it again",
        dir.display()
    ))
}

fn occupied_reason(dir: &Path, what: &str) -> String {
    format!(
        "{} {what} now, so it may still be the folder or hold a file moved into it, and nothing in this folder was changed; unmount its volume, or remove what is there or make it readable, then forget it again",
        dir.display()
    )
}

// A removal leaves an empty `.marfa`.
pub(super) fn left_by_removal(dir: &Path) -> bool {
    Directory::open(dir).is_ok_and(|root| admitted_root(&root).is_ok())
        && !Folder::is_at(dir)
        && occupied(dir).is_some()
}

fn occupied(dir: &Path) -> Option<String> {
    use std::io::ErrorKind;
    match std::fs::symlink_metadata(dir) {
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            None
        }
        Err(error) => Some(format!("cannot be checked ({error})")),
        Ok(found) if !found.is_dir() => Some("is not a directory".into()),
        Ok(_) => match std::fs::read_dir(dir) {
            Ok(entries) => {
                for entry in entries {
                    match entry {
                        Ok(entry) => {
                            if !entry
                                .file_name()
                                .to_str()
                                .is_some_and(super::lists::machine_name)
                            {
                                return Some("is not empty".into());
                            }
                        }
                        Err(error) => return Some(format!("cannot be read ({error})")),
                    }
                }
                None
            }
            Err(error) => Some(format!("cannot be read ({error})")),
        },
    }
}

fn listed() -> Result<Vec<Registered>> {
    Ok(Registry::located()
        .map(|registry| registry.read())
        .transpose()?
        .flatten()
        .unwrap_or_default())
}

fn because(what: &'static str) -> impl FnOnce(&dyn Display) -> String {
    move |error| format!("{what} ({error})")
}

const UNANSWERED: &str = "its directory did not answer in time";

fn opened_state(
    entry_dir: &Path,
    admitted: Option<&str>,
) -> std::result::Result<Directory, String> {
    let (dir, admitted) = (entry_dir.to_path_buf(), admitted.map(str::to_string));
    super::bounded::look(entry_dir, move || open_state(&dir, admitted.as_deref()))
        .unwrap_or_else(|| Err(UNANSWERED.into()))
}

fn open_state(entry_dir: &Path, admitted: Option<&str>) -> std::result::Result<Directory, String> {
    let root = Directory::open(entry_dir)
        .map_err(|error| because("its directory cannot be opened")(&error))?;
    admitted_root(&root).map_err(|error| because("its directory cannot be read")(&error))?;
    if let Some(admitted) = admitted
        && registry::root_identity(&root).as_deref() != Some(admitted)
    {
        return Err("another directory stands at its listed path".into());
    }
    root.child(Path::new(STATE_DIR), false)
        .map_err(|error| because("its saved state cannot be opened")(&error))
}

fn bound_store(
    core: &Core,
    state_dir: &Directory,
) -> Result<(Option<String>, String, Option<String>)> {
    let place = state_dir
        .metadata()
        .ok()
        .as_ref()
        .and_then(super::identity::of)
        .map(|identity| identity.key())
        .unwrap_or_default();
    let mark = state_dir
        .entry_identity(Path::new("core.sqlite"))
        .map_err(|error| CoreError::Store(error.to_string()))?;
    let folder = settings_file::bound(core)?;
    let id = store::meta_get(&*core.conn()?, META_STORE)?;
    Ok((folder, store_key(&place, mark, id.as_deref()), id))
}

fn read(
    entry: &Registered,
    target: &Path,
    listed: bool,
) -> std::result::Result<(Option<Remembering>, Vec<PathBuf>), String> {
    let state_dir = open_state(&entry.dir, entry.root.as_deref())?;
    let core = Core::read_directory(&state_dir, &entry.dir.join(STATE_DIR).join("core.sqlite"))
        .map_err(|error| because("its saved state cannot be read")(&error))?;
    let ((folder, store, store_id), others, held) = (|| -> Result<_> {
        let bound = bound_store(&core, &state_dir)?;
        let conn = core.conn()?;
        Ok((bound, remembered_in(&conn)?, state::journaled(&conn)?))
    })()
    .map_err(|error| because("its saved state cannot be read")(&error))?;
    if folder.as_deref() != Some(entry.folder.as_str())
        || entry.store.is_some() && entry.store != store_id
    {
        return Err("its saved state does not match the folder or store in the registry".into());
    }
    let waited = held.iter().filter_map(|row| match &row.kept {
        Some(state::Kept::Unsure(unsure)) => unsure.waits_on.as_ref(),
        _ => None,
    });
    let alike = others
        .iter()
        .map(|other| &other.dir)
        .chain(waited.flatten())
        .filter(|dir| *dir != target && alike(dir, target))
        .cloned()
        .collect();
    let waiting: Vec<WaitingHold> = held
        .into_iter()
        .filter_map(|row| match row.kept {
            Some(state::Kept::Unsure(unsure)) if unsure.waits_on(target) => Some(WaitingHold {
                still_waits_on: without(&unsure, target),
                file: HeldFile {
                    path: row.path,
                    item: row.item_id,
                    missing_since: row.missing_since,
                    reason: unsure.reason,
                    directory: None,
                    kept: false,
                },
            }),
            _ => None,
        })
        .collect();
    if waiting.is_empty() && !others.iter().any(|other| other.dir == target) {
        return Ok((None, alike));
    }
    let held = if listed { Vec::new() } else { waiting };
    Ok((
        Some(Remembering {
            dir: entry.dir.clone(),
            folder: entry.folder.clone(),
            store,
            held,
        }),
        alike,
    ))
}

const NOT_SHOWN: &str =
    "its saved state is not the one that was shown, so nothing in it was changed";
const MOVED: &str = "its saved state moved out of its directory while it was being changed, so nothing in it was changed";
const NOT_LISTED: &str =
    "the registry no longer lists it as the folder that was shown, so nothing in it was changed";

enum Left {
    Listed,
    ShownListed,
    Because(String),
}

impl Left {
    fn reason(self, target: &Path) -> String {
        match self {
            Left::Listed => format!(
                "the registry lists {}, so every folder finds it again at its next pass and nothing in this one was changed; `folders remove` it first, then forget it",
                target.display()
            ),
            Left::ShownListed => format!(
                "the registry listed {} when it was shown, so nothing in this folder was changed; forget it again",
                target.display()
            ),
            Left::Because(reason) => reason,
        }
    }
}

impl From<String> for Left {
    fn from(reason: String) -> Left {
        Left::Because(reason)
    }
}

impl From<&str> for Left {
    fn from(reason: &str) -> Left {
        Left::Because(reason.into())
    }
}

fn still_at_path(
    holder: &Remembering,
    listed: &[Registered],
    state_dir: &Directory,
) -> std::result::Result<(), String> {
    let entry = listed
        .iter()
        .find(|entry| entry.dir == holder.dir && entry.folder == holder.folder)
        .ok_or(NOT_LISTED)?;
    let now = opened_state(&holder.dir, entry.root.as_deref())?;
    match now.same(state_dir) {
        Ok(true) => Ok(()),
        _ => Err(format!(
            "another folder's saved state stands at {} now, so nothing in the one that was shown was changed",
            holder.dir.display()
        )),
    }
}

#[derive(Default)]
struct Changed {
    released: Vec<String>,
    still_held: Vec<StillHeld>,
    not_released: Vec<String>,
}

fn forget_in(
    holder: &Remembering,
    target: &Path,
    wait: Duration,
) -> std::result::Result<Changed, Left> {
    change_in(holder, target, wait, |tx, written| {
        if let Some(what) = occupied(target) {
            return Ok(Err(occupied_reason(target, &what).into()));
        }
        drop_remembered(tx, &[target.to_path_buf()])?;
        let mut changed = Changed::default();
        for WaitingHold {
            file,
            still_waits_on: shown_waits,
        } in &holder.held
        {
            let Some(row) = state::journaled_at(tx, &file.path, &file.item)? else {
                continue;
            };
            let Some(state::Kept::Unsure(unsure)) = row.kept else {
                continue;
            };
            if row.missing_since != file.missing_since || !unsure.waits_on(target) {
                continue;
            }
            let rest = without(&unsure, target);
            if rest.is_empty() && !shown_waits.is_empty() {
                if !changed.not_released.contains(&file.path) {
                    changed.not_released.push(file.path.clone());
                }
            } else if rest.is_empty() {
                state::journal_keep(tx, &file.path, &file.item, None)?;
                if !changed.released.contains(&file.path) {
                    changed.released.push(file.path.clone());
                }
            } else {
                let narrowed = state::Unsure {
                    reason: if unsure.unanswered {
                        unanswered_reason(&rest)
                    } else {
                        narrowed_reason(&rest, written)
                    },
                    waits_on: Some(rest.clone()),
                    unanswered: unsure.unanswered,
                    away: None,
                };
                state::journal_keep(
                    tx,
                    &file.path,
                    &file.item,
                    Some(&state::Kept::Unsure(narrowed)),
                )?;
                let still = StillHeld {
                    path: file.path.clone(),
                    still_waits_on: rest,
                };
                if !changed.still_held.contains(&still) {
                    changed.still_held.push(still);
                }
            }
        }
        Ok(Ok(changed))
    })
}

fn change_in<T>(
    holder: &Remembering,
    target: &Path,
    wait: Duration,
    change: impl FnOnce(&Connection, &[Registered]) -> Result<std::result::Result<T, Left>>,
) -> std::result::Result<T, Left> {
    let registry_read =
        || listed().map_err(|error| because("the folder registry cannot be read")(&error));
    let entry = registry_read()?
        .into_iter()
        .find(|entry| entry.dir == holder.dir && entry.folder == holder.folder)
        .ok_or(NOT_LISTED)?;
    let state_dir = opened_state(&holder.dir, entry.root.as_deref())?;
    let label = holder.dir.join(STATE_DIR).join("core.sqlite");
    let lock =
        handover::claim_asking(&state_dir, &holder.dir, wait, false).map_err(
            |error| match error {
                CoreError::ReadingHandle => handover::not_handed_over(&holder.dir),
                other => because("it could not be claimed")(&other),
            },
        )?;
    still_at_path(holder, &registry_read()?, &state_dir)?;
    // Compared before any open that can write, which tidies the store.
    let read = Core::read_directory(&state_dir, &label)
        .and_then(|core| bound_store(&core, &state_dir))
        .map_err(|error| because("its saved state cannot be read")(&error))?;
    if read.0.as_deref() != Some(holder.folder.as_str()) || read.1 != holder.store {
        return Err(NOT_SHOWN.into());
    }
    let core = Core::open_claimed(&state_dir, &label, None, Arc::new(lock))
        .map_err(|error| because("its saved state cannot be opened")(&error))?;
    (|| -> Result<std::result::Result<T, Left>> {
        let (folder, store, _) = bound_store(&core, &state_dir)?;
        if folder.as_deref() != Some(holder.folder.as_str()) || store != holder.store {
            return Ok(Err(NOT_SHOWN.into()));
        }
        let conn = core.conn()?;
        let commit = |written: &[Registered]| -> Result<std::result::Result<_, Left>> {
            if let Err(reason) = still_at_path(holder, written, &state_dir) {
                return Ok(Err(reason.into()));
            }
            if written.iter().any(|entry| entry.dir == target) {
                return Ok(Err(Left::Listed));
            }
            let tx = conn.unchecked_transaction()?;
            let changed = match change(&tx, written)? {
                Ok(changed) => changed,
                Err(left) => return Ok(Err(left)),
            };
            // The checks above read the state directory, not the open file,
            // which can move out of it while the registry is awaited.
            if crate::lock::moved(&tx)? {
                return Ok(Err(MOVED.into()));
            }
            tx.commit()?;
            Ok(Ok(changed))
        };
        match Registry::located() {
            Some(registry) => registry.while_written(commit)?,
            None => commit(&[]),
        }
    })()
    .map_err(|error| Left::Because(because("it could not be changed")(&error)))?
}

pub(super) fn drop_remembered(conn: &Connection, gone: &[PathBuf]) -> Result<()> {
    let mut others = remembered_in(conn)?;
    others.retain(|other| !gone.contains(&other.dir));
    let json = serde_json::to_string(&others).map_err(|why| CoreError::Store(why.to_string()))?;
    store::meta_set(conn, META_OTHERS, &json)
}

fn remembered_in(conn: &Connection) -> Result<Vec<Registered>> {
    match store::meta_get(conn, META_OTHERS)? {
        Some(json) => serde_json::from_str(&json).map_err(|error| {
            CoreError::Store(format!("what it remembers cannot be read ({error})"))
        }),
        None => Ok(Vec::new()),
    }
}

fn store_key(place: &str, mark: (u64, u64), id: Option<&str>) -> String {
    format!("{place}/{}:{}/{}", mark.0, mark.1, id.unwrap_or_default())
}

fn without(unsure: &state::Unsure, target: &Path) -> Vec<PathBuf> {
    unsure
        .waits_on
        .iter()
        .flatten()
        .filter(|dir| dir.as_path() != target)
        .cloned()
        .collect()
}

fn unanswered_reason(rest: &[PathBuf]) -> String {
    match rest {
        [dir] => format!(
            "the folder {} did not answer in time, so Marfa cannot tell its delete from a move into it until it does",
            dir.display()
        ),
        rest => format!(
            "{} other folders did not answer in time, so Marfa cannot tell the delete from a move into one of them until they do",
            rest.len()
        ),
    }
}

fn narrowed_reason(rest: &[PathBuf], written: &[Registered]) -> String {
    let is_listed = |dir: &PathBuf| written.iter().any(|entry| &entry.dir == dir);
    match rest {
        [dir] if is_listed(dir) => format!(
            "another folder is on this computer, at {}, so Marfa cannot tell its delete from a move into it; if it is gone, `folders remove` it, then `folders forget` it",
            dir.display()
        ),
        [dir] => format!(
            "the folder {} may hold it, and the registry no longer lists it, so Marfa cannot tell its delete from a move into it; if its volume is not mounted, mount it, and if it is gone, `folders forget` it",
            dir.display()
        ),
        rest if rest.iter().any(is_listed) => format!(
            "{} other folders may hold the file, so Marfa cannot tell its delete from a move into one of them. Use `folders forget` for each folder that is gone. Use `folders remove` first if the registry still lists it.",
            rest.len()
        ),
        rest => format!(
            "{} other folders the registry no longer lists may hold it, so Marfa cannot tell its delete from a move into one of them; mount any whose volume is not mounted, and `folders forget` each that is gone",
            rest.len()
        ),
    }
}

fn alike(one: &Path, other: &Path) -> bool {
    one.to_string_lossy().to_lowercase() == other.to_string_lossy().to_lowercase()
}
