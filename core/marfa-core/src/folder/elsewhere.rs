use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::lists::Lists;
use super::registry::{Registered, Registry};
use super::{Catalog, Folder, STATE_DIR, carries_frontmatter, identity, plainly_inside, state};
use crate::directory::Directory;
use crate::{Core, CoreError, Result, store};
use marfa_rules::names::{folded, name_of};

pub(super) const META_STORE: &str = "folder_store";
const META_LISTED_IN: &str = "folder_listed_in";
pub(super) const META_OTHERS: &str = "folder_others";

pub(super) fn store_id(core: &Core) -> Result<String> {
    let conn = core.conn()?;
    if let Some(id) = store::meta_get(&conn, META_STORE)? {
        return Ok(id);
    }
    let id = uuid::Uuid::now_v7().to_string();
    store::meta_set(&conn, META_STORE, &id)?;
    Ok(id)
}

pub(super) fn listed_store(core: &Core) -> Option<String> {
    let conn = core.conn().ok()?;
    store::meta_get(&conn, META_STORE).ok()?
}

pub(super) fn listed_in(core: &Core, registry: &Registry) {
    if let Ok(conn) = core.conn() {
        let _ = store::meta_set(
            &conn,
            META_LISTED_IN,
            &registry.path().display().to_string(),
        );
    }
}

pub(super) fn lost(core: &Core, registry: &Registry) -> bool {
    !registry.path().exists()
        && core
            .conn()
            .ok()
            .and_then(|conn| store::meta_get(&conn, META_LISTED_IN).ok()?)
            == Some(registry.path().display().to_string())
}

#[cfg(test)]
pub(super) fn remembered_dirs(folder: &Folder) -> Vec<PathBuf> {
    store::meta_get(&folder.core.conn().unwrap(), META_OTHERS)
        .unwrap()
        .map(|json| serde_json::from_str::<Vec<Registered>>(&json).unwrap())
        .unwrap_or_default()
        .into_iter()
        .map(|entry| entry.dir)
        .collect()
}

pub(super) struct Peer {
    root: PathBuf,
    listed_for: String,
    remembered: bool,
    upgradable: bool,
    unanswered: bool,
    root_dir: Option<Directory>,
    folder: Option<Arc<Folder>>,
    members: OnceCell<Option<HashSet<String>>>,
    walked: OnceCell<Walked>,
    bound: OnceCell<Option<HashMap<String, Binding>>>,
    catalog: OnceCell<Option<Catalog>>,
}

struct Binding {
    item: String,
    hash: String,
    identity: Option<String>,
    held: Option<super::Hold>,
}

struct Walked {
    files: Vec<OnDisk>,
    partial: Option<String>,
    hidden: Option<String>,
}

struct OnDisk {
    key: String,
    path: PathBuf,
    captured: Option<super::Captured>,
    mark: Option<String>,
    id: Option<String>,
    unread: bool,
    // Whether the folder's lists take it: a copy they leave out shows no move.
    taken: bool,
    name: String,
    hash: OnceCell<Option<String>>,
}

impl OnDisk {
    fn hash(&self) -> Option<&str> {
        self.hash
            .get_or_init(|| {
                self.captured
                    .as_ref()?
                    .read()
                    .ok()
                    .map(|bytes| state::hash(&bytes))
            })
            .as_deref()
    }
}

impl Peer {
    fn open(entry: Registered, remembered: bool) -> Peer {
        let (root, listed_for) = (entry.dir.clone(), entry.folder.clone());
        super::bounded::look(&root, move || Peer::opened(entry, remembered)).unwrap_or_else(|| {
            Peer {
                root,
                listed_for,
                remembered,
                upgradable: false,
                unanswered: true,
                root_dir: None,
                folder: None,
                members: OnceCell::new(),
                walked: OnceCell::new(),
                bound: OnceCell::new(),
                catalog: OnceCell::new(),
            }
        })
    }

    fn opened(entry: Registered, remembered: bool) -> Peer {
        let root = entry.dir;
        let listed_for = entry.folder.clone();
        let mut root_dir = Directory::open(&root)
            .ok()
            .filter(|root| super::admitted_root(root).is_ok());
        let mut upgradable = false;
        let folder = root_dir.as_ref().and_then(|root_dir| {
            let state_dir = root_dir.child(Path::new(STATE_DIR), false).ok()?;
            let core =
                match Core::read_directory(&state_dir, &root.join(STATE_DIR).join("core.sqlite")) {
                    Ok(core) => core,
                    Err(error) => {
                        upgradable = matches!(
                            error,
                            crate::CoreError::WrongSchema {
                                folder: Some(crate::FolderStore::Upgradable),
                                ..
                            }
                        );
                        return None;
                    }
                };
            let folder = super::settings_file::bound(&core).ok()??;
            if folder != entry.folder
                || entry.store.as_ref().is_some_and(|expected| {
                    core.conn()
                        .ok()
                        .and_then(|conn| store::meta_get(&conn, META_STORE).ok().flatten())
                        .as_ref()
                        != Some(expected)
                })
            {
                return None;
            }
            Some(Arc::new(Folder {
                root: root.clone(),
                root_dir: root_dir.clone(),
                store_mark: state_dir.entry_identity(Path::new("core.sqlite")).ok()?,
                state_dir,
                unflushed: Default::default(),
                writers: Default::default(),
                writer_wait: Default::default(),
                folder,
                core,
                key: std::sync::Mutex::new(None),
                unread_give_ways: std::sync::Mutex::new(Default::default()),
                kept_looked: std::sync::Mutex::new(None),
                unanswered_met: std::sync::atomic::AtomicBool::new(false),
                released: std::sync::Mutex::default(),
                permissions: std::sync::OnceLock::new(),
                refused_renames: std::sync::Mutex::new(Default::default()),
                barred: std::sync::Mutex::new(None),
                health_status: std::sync::Mutex::new(None),
                last_reads: std::sync::Mutex::default(),
                inventory: std::sync::Mutex::default(),
                every_addition: std::sync::atomic::AtomicBool::new(false),
                unwatched: std::sync::atomic::AtomicUsize::new(0),
                heard: Default::default(),
                replaced: None,
            }))
        });
        if folder.is_none() {
            root_dir = None;
        }
        Peer {
            root,
            listed_for,
            remembered,
            upgradable,
            unanswered: false,
            root_dir,
            folder,
            members: OnceCell::new(),
            walked: OnceCell::new(),
            bound: OnceCell::new(),
            catalog: OnceCell::new(),
        }
    }

    fn follows_another(&self, own: &str) -> bool {
        self.folder
            .as_ref()
            .is_some_and(|folder| folder.folder != own)
    }

    fn holds(&self, item_id: &str) -> Option<bool> {
        self.members
            .get_or_init(|| {
                let folder = self.folder.as_ref()?;
                match folder.settings() {
                    // Before its first sync, a folder holds nothing.
                    Err(CoreError::HydrationIncomplete) => Some(HashSet::new()),
                    settings => settings.and_then(|own| folder.members(&own)).ok(),
                }
            })
            .as_ref()
            .map(|members| members.contains(item_id))
    }

    // Whether it has one of the items bound or a write waiting there names one, read again at each call. `None` where it
    // did not answer in time: a caller can hold the registry's lock, which every other folder waits for.
    fn has(&self, items: &[String]) -> Option<bool> {
        let folder = self.folder.clone()?;
        let items = items.to_vec();
        super::bounded::look(&self.root, move || {
            let conn = folder.core.conn().ok()?;
            let named = store::named_by_waiting_writes(&conn).ok()?;
            items.iter().try_fold(false, |has, item| {
                let bound = || state::every_bound_to_item(&conn, item).ok();
                Some(has || named.contains(item) || !bound()?.is_empty())
            })
        })?
    }

    fn file_item(&self, item_id: &str) -> bool {
        let Some(folder) = &self.folder else {
            return false;
        };
        let catalog = self
            .catalog
            .get_or_init(|| crate::catalog::load(&*folder.core.conn().ok()?).ok());
        catalog
            .as_ref()
            .is_some_and(|catalog| folder.file_item(item_id, catalog).unwrap_or(false))
    }

    fn bound(&self) -> &HashMap<String, Binding> {
        static NONE: std::sync::LazyLock<HashMap<String, Binding>> =
            std::sync::LazyLock::new(HashMap::new);
        self.bindings().unwrap_or(&NONE)
    }

    fn bindings(&self) -> Option<&HashMap<String, Binding>> {
        self.bound
            .get_or_init(|| {
                let Some(folder) = &self.folder else {
                    return Some(HashMap::new());
                };
                let rows = state::every_record(&*folder.core.conn().ok()?).ok()?;
                Some(
                    rows.into_iter()
                        .map(|bound| {
                            let binding = Binding {
                                item: bound.item_id,
                                hash: bound.content_hash,
                                identity: bound.identity,
                                held: bound.held,
                            };
                            (bound.path, binding)
                        })
                        .collect(),
                )
            })
            .as_ref()
    }

    fn readable(&self) -> bool {
        self.bindings().is_some() && self.walked().partial.is_none()
    }

    // The binding of a file that left with a refused change comes as `left_refused` gives it.
    fn records(
        &self,
        rows: impl FnOnce(&rusqlite::Connection) -> Result<Vec<state::Bound>>,
    ) -> Vec<state::Bound> {
        let read = || {
            let conn = self.folder.as_ref()?.core.conn().ok()?;
            // One read, so a record and the queue it names agree.
            let read = conn.unchecked_transaction().ok()?;
            let mut found = rows(&read).ok()?;
            for bound in found.iter_mut().filter(|bound| !self.present(&bound.path)) {
                if let Ok(Some(refused)) = super::drain::left_refused(&read, bound) {
                    *bound = refused;
                }
            }
            Some(found)
        };
        read().unwrap_or_default()
    }

    fn awaits(&self, file: &OnDisk, lost: &Lost<'_>, file_item: bool) -> bool {
        let bound = self.bound();
        let known_by_binding = match file.id.as_deref() {
            None => file_item || !carries_frontmatter(&file.path),
            Some(id) => lost.refused && id == lost.item_id,
        };
        known_by_binding
            && !bound.contains_key(&file.key)
            && !bound.values().any(|bound| bound.item == lost.item_id)
            && file.taken
    }

    // Whether a scan of this folder could still bind the note's file to the item its ID line names.
    fn awaits_note(&self, file: &OnDisk, item_id: &str) -> bool {
        let bound = self.bound();
        let read = |hash: &str| file.hash() == Some(hash);
        file.id.as_deref() == Some(item_id)
            && !bound.values().any(|bound| bound.item == item_id)
            && !bound.get(&file.key).is_some_and(|bound| read(&bound.hash))
            && !self
                .folder
                .as_ref()
                .and_then(|folder| state::unheld(&*folder.core.conn().ok()?).ok())
                .and_then(|mut unheld| unheld.remove(&file.key))
                .is_some_and(|(id, hash)| id == item_id && read(&hash))
            && file.taken
    }

    fn present(&self, key: &str) -> bool {
        self.root_dir.as_ref().is_some_and(|root| {
            plainly_inside(root, key) && root.entry_metadata(Path::new(key)).is_ok()
        })
    }

    fn walked(&self) -> &Walked {
        self.walked.get_or_init(|| {
            #[cfg(test)]
            super::test_support::PEERS_WALKED.with(|walked| walked.set(walked.get() + 1));
            let mut walked = super::Walked::default();
            let mut hidden = None;
            let mut own = None;
            let mut partial = if self
                .folder
                .as_ref()
                .is_some_and(|folder| folder.root_gone().is_some())
            {
                Some("the other folder is no longer at its admitted directory".into())
            } else if let Some(root_dir) = &self.root_dir {
                // Before its first sync, a folder has the lists each folder starts with.
                let settings = self
                    .folder
                    .as_ref()
                    .and_then(|folder| folder.settings().ok())
                    .unwrap_or_default();
                own = settings.lists().ok();
                match Lists::wider(&settings.include) {
                    Ok(lists) => {
                        super::walk(&self.root, &self.root, root_dir, &lists, &mut walked);
                        hidden = Some(walked.unlisted.clone());
                        walked
                            .directories
                            .iter()
                            .find(|dir| dir.flag != "package")
                            .map(|dir| format!("{} {}", dir.path, dir.reason))
                    }
                    Err(error) => Some(error.to_string()),
                }
            } else if self.unanswered {
                Some(format!(
                    "the folder {} did not answer in time, so Marfa cannot tell its delete from a move into it until it does",
                    self.root.display()
                ))
            } else if self.upgradable {
                Some(format!(
                    "the folder {} cannot be read until its next push, pull, scan or watch upgrades its saved state to this build's shape",
                    self.root.display()
                ))
            } else if self.remembered {
                Some(format!(
                    "the folder {} cannot be reached, and the registry no longer lists it; if its volume is not mounted, mount it, and if it is gone, `folders forget` it",
                    self.root.display()
                ))
            } else {
                Some(format!(
                    "the folder {} cannot be reached; if it is gone, `folders remove` it, then `folders forget` it",
                    self.root.display()
                ))
            };
            let hidden = hidden.unwrap_or_else(|| partial.clone());
            let files = walked
                .files
                .into_iter()
                .filter_map(|path| {
                    let key = identity::relative(&self.root, &path).ok()?;
                    let captured = walked.opened.remove(&path);
                    let mark = match &captured {
                        Some(captured) => identity::unshared(&captured.metadata.borrow()),
                        None => walked.unread.get(&path).copied(),
                    }
                    .map(|found| found.key());
                    let mut unread = false;
                    let id = if let Some(captured) = &captured {
                        if carries_frontmatter(&path) {
                            match captured.open().and_then(id_of_reader) {
                                Ok(id) => id,
                                Err(error) => {
                                    partial = Some(format!(
                                        "{} cannot be read ({error})",
                                        path.display()
                                    ));
                                    unread = true;
                                    None
                                }
                            }
                        } else {
                            None
                        }
                    } else {
                        partial = Some(format!("{} could not be opened", path.display()));
                        unread = true;
                        None
                    };
                    Some(OnDisk {
                        taken: own.as_ref().is_none_or(|lists| lists.takes(&key)),
                        name: folded(name_of(&key)),
                        key,
                        path,
                        captured,
                        mark,
                        id,
                        unread,
                        hash: OnceCell::new(),
                    })
                })
                .collect();
            Walked {
                files,
                partial,
                hidden,
            }
        })
    }

    fn files(&self) -> &[OnDisk] {
        &self.walked().files
    }
}

fn instance_of(folder: &Folder) -> Option<String> {
    store::meta_get(&*folder.core.conn().ok()?, store::META_INSTANCE_ID).ok()?
}

#[cfg(test)]
fn id_of_file(mut file: std::fs::File) -> Option<String> {
    use std::io::Seek;
    file.rewind().ok()?;
    id_of_reader(file).ok().flatten()
}

type CodeUnit = fn([u8; 2]) -> u16;

pub(super) fn id_of_reader(reader: impl std::io::Read) -> std::io::Result<Option<String>> {
    let mut reader = BufReader::new(reader);
    let (wide, mark): (Option<CodeUnit>, usize) = match reader.fill_buf()? {
        [0xff, 0xfe, ..] => (Some(u16::from_le_bytes), 2),
        [0xfe, 0xff, ..] => (Some(u16::from_be_bytes), 2),
        [b'-', 0, b'-', 0, b'-', 0, ..] => (Some(u16::from_le_bytes), 0),
        [0, b'-', 0, b'-', 0, b'-', ..] => (Some(u16::from_be_bytes), 0),
        _ => (None, 0),
    };
    reader.consume(mark);
    let mut next = || match wide {
        Some(unit) => wide_line(&mut reader, unit),
        None => narrow_line(&mut reader),
    };
    let Some(line) = next()? else {
        return Ok(None);
    };
    let first = line.strip_prefix(super::document::MARK).unwrap_or(&line);
    if first != super::document::FENCE {
        return Ok(None);
    }
    while let Some(line) = next()? {
        if marfa_rules::body::closes_front_matter(&line) {
            return Ok(None);
        }
        if let Some(value) = line.strip_prefix("marfa_id:") {
            return Ok(super::document::id_value(value.as_bytes()));
        }
    }
    Ok(None)
}

const LINE_LIMIT: usize = 4096;

fn narrow_line(reader: &mut impl BufRead) -> std::io::Result<Option<String>> {
    let mut line = Vec::new();
    if (&mut *reader)
        .take(LINE_LIMIT as u64)
        .read_until(b'\n', &mut line)?
        == 0
    {
        return Ok(None);
    }
    if line.len() == LINE_LIMIT && line.last() != Some(&b'\n') {
        reader.skip_until(b'\n')?;
        return Ok(Some(String::new()));
    }
    let line = String::from_utf8_lossy(&line);
    Ok(Some(line.trim_end_matches(['\n', '\r']).to_string()))
}

fn wide_line(
    reader: &mut impl BufRead,
    unit: fn([u8; 2]) -> u16,
) -> std::io::Result<Option<String>> {
    let mut units = Vec::new();
    let mut pair = [0u8; 2];
    let (mut ended, mut long) = (false, false);
    loop {
        match reader.read_exact(&mut pair) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                ended = true;
                break;
            }
            Err(error) => return Err(error),
        }
        let read = unit(pair);
        if read == u16::from(b'\n') {
            break;
        }
        if units.len() == LINE_LIMIT {
            long = true;
        } else {
            units.push(read);
        }
    }
    if ended && units.is_empty() {
        return Ok(None);
    }
    if long {
        return Ok(Some(String::new()));
    }
    let line = String::from_utf16_lossy(&units);
    Ok(Some(line.trim_end_matches('\r').to_string()))
}

pub(super) struct Lost<'a> {
    pub path: &'a str,
    pub item_id: &'a str,
    pub identity: Option<&'a str>,
    pub content_hash: Option<&'a str>,
    // Whether its binding has a change the server refused: `folder-files/moved-binding-kept`.
    pub refused: bool,
}

impl<'a> From<&'a state::Journaled> for Lost<'a> {
    fn from(row: &'a state::Journaled) -> Lost<'a> {
        Lost {
            path: &row.path,
            item_id: &row.item_id,
            identity: row.identity.as_deref(),
            content_hash: row.content_hash.as_deref(),
            refused: false,
        }
    }
}

impl<'a> From<&'a state::Bound> for Lost<'a> {
    fn from(bound: &'a state::Bound) -> Lost<'a> {
        Lost {
            path: &bound.path,
            item_id: &bound.item_id,
            identity: bound.identity.as_deref(),
            content_hash: Some(&bound.content_hash),
            refused: false,
        }
    }
}

fn asked_draft(payload: &str) -> Option<crate::Draft> {
    let asked: serde_json::Value = serde_json::from_str(payload).ok()?;
    let text = |field: &str| asked.get(field).and_then(|value| value.as_str());
    Some(crate::Draft {
        r#type: text("type")?.to_string(),
        id: text("id").map(str::to_string),
        properties: asked.get("properties")?.as_object()?.clone(),
        tags: serde_json::from_value(asked.get("tags").cloned().unwrap_or_default())
            .unwrap_or_default(),
        tier: crate::model::Tier::parse_wire(text("tier")).ok()?,
        occurred_at: text("occurred_at").map(str::to_string),
        ..crate::Draft::default()
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Taken {
    Copy,
    Withdrawn,
}

pub(super) struct MovedCopy {
    pub record: state::Bound,
    pub create: super::bases::Generation,
    // The copy as that directory asked for it, which the directory the file moved to asks for again unless it holds bytes.
    pub draft: Option<crate::Draft>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Among {
    Every,
    Readable,
}

pub(super) enum Look {
    Moved,
    Arriving,
    Nowhere,
    Unsure(state::Unsure),
}

pub(super) struct Peers<'a> {
    of: &'a Folder,
    doubt: Option<String>,
    loaded: OnceCell<Loaded>,
    answered: OnceCell<bool>,
}

#[derive(Default)]
struct Loaded {
    peers: Vec<Peer>,
    unreadable: Option<String>,
    unrecorded: Option<String>,
}

impl<'a> Peers<'a> {
    pub(super) fn of(folder: &'a Folder, doubt: Option<String>) -> Peers<'a> {
        Peers {
            of: folder,
            doubt,
            loaded: OnceCell::new(),
            answered: OnceCell::new(),
        }
    }

    fn loaded(&self) -> &Loaded {
        self.loaded.get_or_init(|| {
            let Some(registry) = Registry::located() else {
                return Loaded::default();
            };
            // This root and every listed entry are already resolved, and
            // resolving an entry again would follow a link that has replaced
            // its directory since.
            let own = &self.of.root;
            let listed = match registry.folders() {
                Ok(listed) => listed,
                Err(error) => {
                    return Loaded {
                        unreadable: Some(error.to_string()),
                        ..Loaded::default()
                    };
                }
            };
            let conn = self.of.core.conn();
            let stored = conn
                .as_ref()
                .ok()
                .and_then(|conn| store::meta_get(conn, META_OTHERS).ok()?);
            let known: Vec<Registered> = stored
                .as_deref()
                .and_then(|json| serde_json::from_str(json).ok())
                .unwrap_or_default();
            let mut others: Vec<Registered> = listed
                .into_iter()
                .filter(|entry| &entry.dir != own)
                .collect();
            let listed = others.len();
            for entry in known {
                let listed = others.iter().any(|other| other.dir == entry.dir);
                if !listed && &entry.dir != own {
                    others.push(entry);
                }
            }
            let recorded = conn.and_then(|conn| {
                let json = serde_json::to_string(&others)
                    .map_err(|error| crate::CoreError::Store(error.to_string()))?;
                if stored.as_deref() == Some(json.as_str()) {
                    return Ok(());
                }
                store::meta_set(&conn, META_OTHERS, &json)
            });
            let peers: Vec<Peer> = others
                .into_iter()
                .enumerate()
                .map(|(at, entry)| Peer::open(entry, at >= listed))
                .collect();
            if peers.iter().any(|peer| peer.unanswered) {
                self.of.met_unanswered();
            }
            Loaded {
                peers,
                unreadable: None,
                unrecorded: recorded.err().map(|error| error.to_string()),
            }
        })
    }

    fn all(&self) -> &[Peer] {
        &self.loaded().peers
    }

    pub(super) fn remember(&self) -> std::result::Result<(), String> {
        match &self.loaded().unrecorded {
            Some(why) => Err(format!(
                "the other folders on this computer could not be recorded ({why}), so Marfa cannot tell its delete from a move into one of them"
            )),
            None => Ok(()),
        }
    }

    // folder-files/missing-file-unanswered-kept: asked once, before the other folders are walked, so that no delete is queued long before the server can take it.
    pub(super) fn server_answers(&self) -> bool {
        *self.answered.get_or_init(|| {
            self.all().is_empty() || self.of.answers_as_its_instance().unwrap_or(false)
        })
    }

    // folder-files/missing-file-trace-held, folder-files/missing-file-children-held: why the file waits for the person, though `moved_to` found it nowhere.
    pub(super) fn withheld(
        &self,
        lost: &Lost<'_>,
        note: bool,
        archived_away: bool,
    ) -> Result<Option<state::Unsure>> {
        if self.all().is_empty() {
            return Ok(None);
        }
        let (edges, going) = {
            let conn = self.of.core.conn()?;
            let types = crate::edge_rules::held_edge_types(&conn)?;
            let [children, parts] = crate::restored::trash_follows(&types);
            (
                store::edges_from(&conn, lost.item_id)?,
                store::restored::led_to(&conn, lost.item_id, &children, &parts)?,
            )
        };
        let placed = |peer: &&Peer| {
            edges.iter().any(|edge| {
                edge.edge_type == super::placement::PLACEMENT_EDGE && edge.to_id == peer.listed_for
            })
        };
        let roots: Vec<&Path> = self
            .all()
            .iter()
            .filter(|peer| archived_away || peer.remembered || placed(peer))
            .map(|peer| peer.root.as_path())
            .collect();
        match others_withhold(&roots).or_else(|| self.kept_by(&going, true)) {
            None if note && carries_frontmatter(Path::new(lost.path)) => self.alike(lost),
            kept => Ok(kept),
        }
    }

    fn kept_by(&self, items: &[String], query: bool) -> Option<state::Unsure> {
        self.all().iter().find_map(|peer| {
            let has = peer.has(items);
            let holds = match has {
                Some(false) if query => items
                    .iter()
                    .try_fold(false, |holds, item| Some(holds || peer.holds(item)?)),
                has => has,
            };
            let at = peer.root.display();
            let reason = match holds {
                Some(false) => return None,
                Some(true) => format!(
                    "the folder {at} has its item or one that goes to the bin with it, so its delete could take a file from there"
                ),
                None => format!("whether the folder {at} has its item cannot be read"),
            };
            Some(state::Unsure {
                unanswered: has.is_none(),
                ..state::Unsure::on(reason, vec![peer.root.clone()])
            })
        })
    }

    // A file there that had the note's name, and the same text as far as the records say.
    fn alike(&self, lost: &Lost<'_>) -> Result<Option<state::Unsure>> {
        let own = state::bound_at(&*self.of.core.conn()?, lost.path)?
            .filter(|own| own.item_id == lost.item_id)
            .and_then(|own| own.presentation);
        let name = folded(name_of(lost.path));
        for peer in self.all() {
            let Some(folder) = &peer.folder else {
                continue;
            };
            for file in peer.files() {
                if !file.taken || file.name != name {
                    continue;
                }
                let read = folder.core.conn();
                let there = match read.and_then(|conn| state::bound_at(&conn, &file.key)) {
                    Ok(there) => there.and_then(|there| there.presentation),
                    Err(_) => {
                        let at = peer.root.display();
                        return Ok(Some(state::Unsure {
                            unanswered: true,
                            ..state::Unsure::on(
                                format!("the record of the folder at {at} cannot be read"),
                                vec![peer.root.clone()],
                            )
                        }));
                    }
                };
                let texts = own.as_ref().zip(there.as_ref());
                if texts.is_none_or(|(own, there)| own.body() == there.body()) {
                    return Ok(Some(state::Unsure::on(
                        format!(
                            "{} has its name and may be the same note, so Marfa cannot tell its delete from a move there",
                            file.path.display()
                        ),
                        vec![peer.root.clone()],
                    )));
                }
            }
        }
        Ok(None)
    }

    // The registry's lock keeps out a folder added since the look, and a folder that took the file since binds it.
    pub(super) fn while_untaken<T>(
        &self,
        item_id: &str,
        delete: impl FnOnce() -> Result<T>,
    ) -> Result<std::result::Result<T, state::Unsure>> {
        let Some(registry) = Registry::located() else {
            return delete().map(Ok);
        };
        let withheld = |listed: &[Registered]| {
            let known =
                |dir: &Path| dir == self.of.root || self.all().iter().any(|peer| peer.root == dir);
            match listed.iter().find(|entry| !known(&entry.dir)) {
                // Decided again once a look has read it.
                Some(added) => Some(state::Unsure {
                    unanswered: true,
                    ..others_withhold(&[added.dir.as_path()])?
                }),
                None => self.kept_by(&[item_id.to_string()], false),
            }
        };
        match registry.while_alone(withheld, delete) {
            Ok(Ok(deleted)) => deleted.map(Ok),
            Ok(Err(why)) => Ok(Err(why)),
            Err(error) => Ok(Err(state::Unsure::why(format!(
                "the list of folders on this computer cannot be read ({error}), so Marfa cannot tell its delete from a move into another folder"
            )))),
        }
    }

    fn other_folders(&self) -> impl Iterator<Item = &Peer> {
        self.all()
            .iter()
            .filter(|peer| peer.follows_another(&self.of.folder))
    }

    pub(super) fn unreadable(&self) -> Option<&str> {
        self.loaded().unreadable.as_deref()
    }

    // Err when only a folder that did not answer could change the answer.
    fn unless_unanswered<'p>(
        found: bool,
        asked: impl Iterator<Item = &'p Peer>,
    ) -> std::result::Result<bool, state::Unsure> {
        let roots: Vec<PathBuf> = asked
            .filter(|peer| peer.unanswered)
            .map(|peer| peer.root.clone())
            .collect();
        match roots.first() {
            Some(first) if !found => Err(state::Unsure {
                unanswered: true,
                ..state::Unsure::on(
                    format!(
                        "the folder {} did not answer in time, and Marfa waits until it does to tell whether it holds this file",
                        first.display()
                    ),
                    roots,
                )
            }),
            _ => Ok(found),
        }
    }

    pub(super) fn carry(&self, item_id: &str) -> std::result::Result<bool, state::Unsure> {
        let found = self.other_folders().any(|peer| {
            peer.files()
                .iter()
                .any(|file| file.id.as_deref() == Some(item_id))
        });
        let own = &self.of.folder;
        Self::unless_unanswered(
            found,
            self.all().iter().filter(|peer| &peer.listed_for != own),
        )
    }

    pub(super) fn arriving(&self, item_id: &str) -> std::result::Result<bool, state::Unsure> {
        let found = self.all().iter().any(|peer| {
            peer.folder.is_some()
                && peer.files().iter().any(|file| {
                    file.id.as_deref() == Some(item_id)
                        && peer
                            .bound()
                            .get(&file.key)
                            .is_none_or(|bound| bound.item != item_id)
                })
        });
        Self::unless_unanswered(found, self.all().iter())
    }

    // folder-guards/restore-moved-elsewhere. A file with no ID is looked for only where `moved_to` found it `arriving`.
    pub(super) fn taker(&self, lost: &Lost<'_>, file_item: bool, arriving: bool) -> Option<&Path> {
        let own = instance_of(self.of);
        let same_instance = |peer: &Peer| match (&own, peer.folder.as_deref().and_then(instance_of))
        {
            (Some(own), Some(theirs)) => *own == theirs,
            _ => true,
        };
        let is_it = |file: &OnDisk| {
            lost.identity.is_some() && file.mark.as_deref() == lost.identity
                || file.hash().is_some() && file.hash() == lost.content_hash
        };
        self.all()
            .iter()
            .find(|peer| {
                same_instance(peer)
                    && peer.files().iter().any(|file| match file.id {
                        None => arriving && peer.awaits(file, lost, file_item) && is_it(file),
                        Some(_) => !file_item && peer.awaits_note(file, lost.item_id),
                    })
            })
            .map(|peer| peer.root.as_path())
    }

    pub(super) fn held_elsewhere(&self, item_id: &str) -> std::result::Result<bool, state::Unsure> {
        let found = self.all().iter().any(|peer| {
            peer.folder.as_ref().is_some_and(|folder| {
                folder
                    .core
                    .get(item_id)
                    .ok()
                    .flatten()
                    .is_some_and(|item| !marfa_rules::folder::is_hidden(&item.r#type))
            })
        });
        Self::unless_unanswered(found, self.all().iter())
    }

    pub(super) fn left_behind(
        &self,
        mark: Option<&str>,
        hash: &str,
        markdown: bool,
    ) -> Option<state::Bound> {
        let takes = |peer: &Peer, bound: &state::Bound, by_bytes: bool| {
            peer.file_item(&bound.item_id)
                || !(markdown || by_bytes && carries_frontmatter(Path::new(&bound.path)))
        };
        let whole = |peer: &Peer, bound: state::Bound| state::Bound {
            path: peer.root.join(&bound.path).display().to_string(),
            ..bound
        };
        if let Some((peer, found)) = mark.and_then(|mark| self.left_as(mark, |_| true)) {
            return takes(peer, &found, false).then(|| whole(peer, found));
        }
        let mut same_bytes: Vec<state::Bound> = Vec::new();
        for peer in self.all() {
            let found = peer.records(|conn| state::records_with_hash(conn, hash));
            same_bytes.extend(
                found
                    .into_iter()
                    .filter(|bound| !peer.present(&bound.path) && takes(peer, bound, true))
                    .map(|bound| whole(peer, bound)),
            );
        }
        let item = same_bytes.first()?.item_id.clone();
        same_bytes
            .iter()
            .all(|bound| bound.item_id == item)
            .then(|| same_bytes.into_iter().max_by_key(known_to))?
    }

    // The latest record of the file at `mark` that a directory it left holds: each keeps its own until it looks for the file.
    fn left_as(
        &self,
        mark: &str,
        of: impl Fn(&state::Bound) -> bool,
    ) -> Option<(&Peer, state::Bound)> {
        let found = self.all().iter().flat_map(|peer| {
            let records = peer.records(|conn| state::records_with_identity(conn, mark));
            records.into_iter().map(move |bound| (peer, bound))
        });
        found
            .filter(|(peer, bound)| of(bound) && !peer.present(&bound.path))
            .max_by_key(|(_, bound)| known_to(bound))
    }

    /// The record another directory on this machine holds of `item_id`: for the file at `mark`, which has left that directory, for one with the bytes `hash` that has left it with a refused change, or for a file of it with the bytes `hash` in a directory that follows `same`, the folder this one follows.
    pub(super) fn record_of(
        &self,
        (mark, hash): (Option<&str>, &str),
        item_id: &str,
        same: &str,
    ) -> Option<state::Bound> {
        let moved = mark.and_then(|mark| self.left_as(mark, |bound| bound.item_id == item_id));
        moved.map(|(_, bound)| bound).or_else(|| {
            // folder-files/id-checkout: only that directory's own file is based on what it recorded; any other is judged.
            let found: Vec<(&Peer, state::Bound)> = self
                .all()
                .iter()
                .flat_map(|peer| {
                    let records = peer.records(|conn| {
                        let records = state::records_of(conn, item_id)?.into_iter();
                        let bounds = records.map(|record| record.bound);
                        Ok(bounds.filter(|bound| bound.content_hash == hash).collect())
                    });
                    records.into_iter().map(move |bound| (peer, bound))
                })
                .collect();
            let last = found
                .iter()
                .filter(|(peer, bound)| !peer.present(&bound.path))
                .map(|(_, bound)| known_to(bound))
                .max();
            found
                .into_iter()
                .find(|(peer, bound)| {
                    !bound.unproven()
                        && (!peer.follows_another(same)
                            || bound.content_hash == state::UNTAKEN
                                && Some(known_to(bound)) == last)
                })
                .map(|(_, bound)| bound)
        })
    }

    // folder-files/unproven-copy-moved: only while that directory still holds the request for the copy.
    pub(super) fn copy_moved(
        &self,
        mark: Option<&str>,
        item_id: &str,
        same: &str,
    ) -> Option<MovedCopy> {
        let mark = mark?;
        self.all().iter().find_map(|peer| {
            let folder = peer
                .folder
                .as_ref()
                .filter(|folder| folder.folder == same)?;
            let conn = folder.core.conn().ok()?;
            // One read, so the record and the queue it names agree.
            let read = conn.unchecked_transaction().ok()?;
            let record = state::records_with_identity(&read, mark)
                .ok()?
                .into_iter()
                .find(|bound| {
                    bound.held.is_none()
                        && bound.bases.copy_of.is_some()
                        && (bound.item_id == item_id
                            || bound.bases.copy_of.as_deref() == Some(item_id))
                        && !peer.present(&bound.path)
                })?;
            let create = state::copy_asked(&read, &record).ok()??;
            let draft = asked_draft(&store::payload_of(&read, create.write()?).ok()?);
            Some(MovedCopy {
                record,
                create,
                draft,
            })
        })
    }

    // folder-files/unproven-copy-moved-handed: a directory of the folder this computer lists holds the file bound to the copy, or to its original once the copy was withdrawn there.
    pub(super) fn taken(
        &self,
        bound: &state::Bound,
        same: &str,
    ) -> std::result::Result<Option<Taken>, state::Unsure> {
        let Some(identity) = bound.identity.as_deref() else {
            return Ok(None);
        };
        let listed = || {
            self.all()
                .iter()
                .filter(|peer| !peer.remembered && peer.listed_for == same)
        };
        let taken = listed()
            .filter(|peer| peer.folder.is_some())
            .find_map(|peer| {
                peer.files()
                    .iter()
                    .filter(|file| file.mark.as_deref() == Some(identity))
                    .find_map(|file| {
                        let binding = peer.bound().get(&file.key)?;
                        if binding.identity.as_deref() != Some(identity) {
                            return None;
                        }
                        if binding.item == bound.item_id {
                            return Some(Taken::Copy);
                        }
                        (bound.bases.copy_of.as_deref() == Some(binding.item.as_str())
                            && binding.held == Some(super::Hold::CopyWithdrawn))
                        .then_some(Taken::Withdrawn)
                    })
            });
        Self::unless_unanswered(taken.is_some(), listed()).map(|_| taken)
    }

    pub(super) fn moved_to(
        &self,
        lost: &Lost<'_>,
        held_here: bool,
        file_item: bool,
        among: Among,
    ) -> Look {
        let every = among == Among::Every;
        if every && let Some(why) = self.doubt.as_deref().or(self.unreadable()) {
            return Look::Unsure(state::Unsure::why(why));
        }
        let peers: Vec<&Peer> = self
            .all()
            .iter()
            .filter(|peer| every || peer.readable())
            .collect();
        let item = lost.item_id;
        let arrival = |peer: &Peer, file: &OnDisk| {
            if peer.awaits(file, lost, file_item) {
                Look::Arriving
            } else {
                Look::Moved
            }
        };
        let unsure = |reason: String, on: &[&Peer]| {
            let mut roots: Vec<PathBuf> = Vec::new();
            for peer in on {
                if !roots.contains(&peer.root) {
                    roots.push(peer.root.clone());
                }
            }
            Look::Unsure(state::Unsure {
                unanswered: on.iter().any(|peer| peer.unanswered),
                ..state::Unsure::on(reason, roots)
            })
        };
        if let Some(peer) = peers.iter().find(|peer| peer.bindings().is_none()) {
            return unsure(
                format!(
                    "the record of the folder at {} cannot be read",
                    peer.root.display()
                ),
                &[peer],
            );
        }
        let hidden: Vec<&Peer> = peers
            .iter()
            .copied()
            .filter(|peer| peer.walked().hidden.is_some())
            .collect();
        let first = hidden
            .iter()
            .find(|peer| peer.unanswered)
            .or(hidden.first());
        if let Some(why) = first.and_then(|peer| peer.walked().hidden.clone()) {
            return unsure(why, &hidden);
        }
        let theirs = |peer: &Peer, file: &OnDisk| {
            held_here
                && peer.holds(item) == Some(true)
                && peer
                    .bound()
                    .get(&file.key)
                    .is_some_and(|bound| bound.item == item)
        };
        if let Some(identity) = lost.identity {
            let same: Vec<(&Peer, &OnDisk)> = peers
                .iter()
                .flat_map(|peer| {
                    peer.files()
                        .iter()
                        .filter(|file| file.taken && file.mark.as_deref() == Some(identity))
                        .map(move |file| (*peer, file))
                })
                .collect();
            match same.as_slice() {
                [] => {}
                [(peer, file)] => {
                    if let Some(bound) = peer.bound().get(&file.key)
                        && (bound.item != item || bound.identity.as_deref() != Some(identity))
                    {
                        return unsure(
                            format!(
                                "{} is the same file on the disk, and the folder there already holds it as a file of its own",
                                file.path.display()
                            ),
                            &[peer],
                        );
                    }
                    let also: Vec<&Peer> = peers
                        .iter()
                        .flat_map(|other| {
                            other
                                .files()
                                .iter()
                                .filter(move |also| {
                                    also.id.as_deref() == Some(item) && !theirs(other, also)
                                })
                                .map(move |also| (*other, also))
                        })
                        .filter(|(other, also)| {
                            !(std::ptr::eq(*other, *peer) && also.key == file.key)
                        })
                        .map(|(other, _)| other)
                        .collect();
                    if !also.is_empty() {
                        let others = match also.len() {
                            1 => "another file in the other folders carries".to_string(),
                            also => format!("{also} other files in the other folders carry"),
                        };
                        let mut on = vec![*peer];
                        on.extend(also);
                        return unsure(
                            format!(
                                "{} is the same file on the disk, and {others} its id, so which it became cannot be told",
                                file.path.display()
                            ),
                            &on,
                        );
                    }
                    if let Some((other, unread)) = peers
                        .iter()
                        .flat_map(|other| other.files().iter().map(move |also| (*other, also)))
                        .find(|(other, also)| {
                            also.unread
                                && carries_frontmatter(&also.path)
                                && !(std::ptr::eq(*other, *peer) && also.key == file.key)
                        })
                    {
                        return unsure(
                            format!(
                                "{} is the same file on the disk, and {} could not be read, so it may carry its id too",
                                file.path.display(),
                                unread.path.display()
                            ),
                            &[*peer, other],
                        );
                    }
                    return arrival(peer, file);
                }
                _ => {
                    let on: Vec<&Peer> = same.iter().map(|(peer, _)| *peer).collect();
                    return unsure(
                        format!(
                            "{} files in other folders are the same file on the disk, and which it became cannot be told",
                            same.len()
                        ),
                        &on,
                    );
                }
            }
        }
        let partial: Vec<&Peer> = peers
            .iter()
            .copied()
            .filter(|peer| peer.walked().partial.is_some())
            .collect();
        if let Some(why) = partial
            .first()
            .and_then(|peer| peer.walked().partial.clone())
        {
            return unsure(why, &partial);
        }
        if !file_item && carries_frontmatter(Path::new(lost.path)) {
            let (found, files): (Vec<&Peer>, Vec<&OnDisk>) = peers
                .iter()
                .flat_map(|peer| {
                    peer.files()
                        .iter()
                        .filter(move |file| {
                            file.taken && file.id.as_deref() == Some(item) && !theirs(peer, file)
                        })
                        .map(move |file| (*peer, file))
                })
                .unzip();
            return match files.as_slice() {
                [] => Look::Nowhere,
                [file] => arrival(found[0], file),
                several => unsure(
                    format!(
                        "{} files in other folders carry its id, and which it became cannot be told",
                        several.len()
                    ),
                    &found,
                ),
            };
        }
        let Some(lost_hash) = lost.content_hash else {
            return Look::Nowhere;
        };
        if let Some(peer) = peers.iter().find(|peer| {
            peer.bound()
                .values()
                .any(|bound| bound.item != item && bound.hash == lost_hash)
        }) {
            return unsure(
                format!(
                    "the folder at {} knows another item by its bytes, and which item a file with them is cannot be told",
                    peer.root.display()
                ),
                &[peer],
            );
        }
        let mut matches = 0;
        let mut last = None;
        let mut matched: Vec<&Peer> = Vec::new();
        for peer in peers.iter().copied() {
            let bound = peer.bound();
            for file in peer.files() {
                if !file.taken
                    || carries_frontmatter(&file.path) && (!file_item || file.id.is_some())
                    || theirs(peer, file)
                {
                    continue;
                }
                let same = match bound.get(&file.key) {
                    Some(bound) => bound.item == item && bound.hash == lost_hash,
                    None => match file.hash() {
                        Some(hash) => hash == lost_hash,
                        None => {
                            return unsure(
                                format!(
                                    "{} could not be read in the other folder",
                                    file.path.display()
                                ),
                                &[peer],
                            );
                        }
                    },
                };
                if same {
                    matches += 1;
                    last = Some((peer, file));
                    matched.push(peer);
                }
            }
        }
        match (matches, last) {
            (1, Some((peer, file))) => {
                match self
                    .of
                    .core
                    .conn()
                    .and_then(|conn| state::records_with_hash(&conn, lost_hash))
                {
                    Ok(sources) => match sources
                        .iter()
                        .filter(|source| source.path != lost.path || source.item_id != item)
                        .count()
                    {
                        0 => arrival(peer, file),
                        others => unsure(
                            format!(
                                "{} files in this folder have its bytes, and which of them a file with them is cannot be told",
                                others + 1
                            ),
                            &[peer],
                        ),
                    },
                    Err(error) => Look::Unsure(state::Unsure::why(format!(
                        "which of this folder's files have its bytes cannot be read ({error})"
                    ))),
                }
            }
            (0, _) => Look::Nowhere,
            _ => unsure(
                format!(
                    "{} files in other folders have its bytes, and which it became cannot be told",
                    matches
                ),
                &matched,
            ),
        }
    }
}

// Of two records of one file, the later one has the greater.
fn known_to(bound: &state::Bound) -> (Option<i64>, i64) {
    let known = bound.bases.last_known().map(|known| known.version);
    (known, bound.bases.next)
}

fn others_withhold(roots: &[&Path]) -> Option<state::Unsure> {
    let reason = match roots {
        [] => return None,
        [root] => format!(
            "another folder is on this computer, at {}, so Marfa cannot tell its delete from a move into it",
            root.display()
        ),
        roots => format!(
            "{} other folders are on this computer, so Marfa cannot tell its delete from a move into one of them",
            roots.len()
        ),
    };
    Some(state::Unsure::on(
        reason,
        roots.iter().map(|root| root.to_path_buf()).collect(),
    ))
}

#[cfg(test)]
fn id_of(path: &Path) -> Option<String> {
    id_of_file(std::fs::File::open(path).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn an_unreadable_moved_file_keeps_its_peer_identity() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let from = temp.path().join("from");
        let to = temp.path().join("to");
        std::fs::create_dir(&from).unwrap();
        std::fs::create_dir(&to).unwrap();
        let note = from.join("note.md");
        std::fs::write(&note, "---\nmarfa_id: n1\n---\noriginal\n").unwrap();
        let mark = identity::of(&crate::directory::Metadata::at(&note).unwrap())
            .unwrap()
            .key();
        let peer = || Peer {
            root: to.clone(),
            listed_for: String::new(),
            remembered: false,
            upgradable: false,
            unanswered: false,
            root_dir: Some(Directory::open(&to).unwrap()),
            folder: None,
            members: OnceCell::new(),
            walked: OnceCell::new(),
            bound: OnceCell::new(),
            catalog: OnceCell::new(),
        };
        let moved = to.join("moved.md");
        std::fs::rename(&note, &moved).unwrap();
        let readable = peer();
        assert_eq!(readable.files()[0].mark.as_deref(), Some(mark.as_str()));
        assert_eq!(readable.files()[0].id.as_deref(), Some("n1"));
        let _sealed = crate::test_folders::locked(&moved, 0o000);
        let unreadable = peer();
        let retained = unreadable
            .files()
            .iter()
            .any(|file| file.mark.as_deref() == Some(mark.as_str()));
        std::fs::set_permissions(&moved, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(retained, "the peer lost the moved file's observed identity");
    }

    #[test]
    fn a_peer_whose_directory_now_leads_into_this_folder_stays_a_peer() {
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let make = |dir: &Path, folder: &str| {
            std::fs::create_dir_all(dir.join(STATE_DIR)).unwrap();
            let core = Core::open(dir.join(STATE_DIR).join("core.sqlite"), None).unwrap();
            super::super::settings_file::bind(&core, folder).unwrap();
        };
        let first = temp.path().join("a/notes");
        let second = temp.path().join("b/notes");
        make(&first, "01a00000-0000-7000-8000-000000000001");
        make(&second, "01a00000-0000-7000-8000-000000000002");
        drop(Folder::open(&first, None).unwrap());
        drop(Folder::open(&second, None).unwrap());
        std::fs::rename(temp.path().join("a"), temp.path().join("a-moved")).unwrap();
        std::os::unix::fs::symlink(temp.path().join("b"), temp.path().join("a")).unwrap();

        let folder = Folder::open(&second, None).unwrap();
        let peers = Peers::of(&folder, None);
        let listed = peers.all().iter().find(|peer| peer.root == first);
        assert!(
            listed.is_some_and(|peer| peer.root_dir.is_none()),
            "a folder listed where a link now leads into this one was not kept as a peer it cannot read"
        );
    }

    #[test]
    fn a_remembered_peer_whose_state_was_removed_stays_a_peer_it_cannot_read() {
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let make = |dir: &Path, folder: &str| {
            std::fs::create_dir_all(dir.join(STATE_DIR)).unwrap();
            let core = Core::open(dir.join(STATE_DIR).join("core.sqlite"), None).unwrap();
            super::super::settings_file::bind(&core, folder).unwrap();
        };
        let own = temp.path().join("own");
        let removed = temp.path().join("removed");
        let replaced = temp.path().join("replaced");
        make(&own, "01a00000-0000-7000-8000-0000000000a1");
        make(&removed, "01a00000-0000-7000-8000-0000000000a2");
        make(&replaced, "01a00000-0000-7000-8000-0000000000a3");
        let identity = Directory::open(&replaced)
            .unwrap()
            .metadata()
            .ok()
            .and_then(|metadata| identity::of(&metadata))
            .map(|identity| identity.key());
        let remembered = |dir: &Path, folder: &str, root: Option<String>| Registered {
            dir: dir.to_path_buf(),
            folder: folder.to_string(),
            store: Some(format!("store-{folder}")),
            root,
        };
        let known = vec![
            remembered(&removed, "removed", None),
            remembered(&replaced, "replaced", identity),
        ];
        std::fs::remove_dir_all(removed.join(STATE_DIR)).unwrap();
        std::fs::rename(&replaced, temp.path().join("replaced-away")).unwrap();
        std::fs::create_dir(&replaced).unwrap();

        let folder = Folder::open(&own, None).unwrap();
        store::meta_set(
            &folder.core.conn().unwrap(),
            META_OTHERS,
            &serde_json::to_string(&known).unwrap(),
        )
        .unwrap();
        let peers = Peers::of(&folder, None);
        let remaining: Vec<&Path> = peers.all().iter().map(|peer| peer.root.as_path()).collect();
        assert!(
            peers
                .all()
                .iter()
                .any(|peer| peer.root == removed && peer.folder.is_none()),
            "a folder taken off the computer, whose directory may hold a moved file, was dropped"
        );
        assert!(
            remaining.contains(&replaced.as_path()),
            "a remembered folder whose directory was replaced by an empty one was dropped"
        );
    }

    #[test]
    fn a_file_that_is_not_text_leaves_the_other_folder_complete() {
        let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let root = dir.path().canonicalize().unwrap();
        let mut utf16: Vec<u8> = vec![0xff, 0xfe];
        for unit in "---\nmarfa_id: n9\n---\nbody\n".encode_utf16() {
            utf16.extend(unit.to_le_bytes());
        }
        std::fs::write(root.join("utf16.md"), &utf16).unwrap();
        let mut big_endian: Vec<u8> = vec![0xfe, 0xff];
        for unit in "---\r\nmarfa_id: \"n8\"\r\n---\r\nb\u{e9}\u{1f600}\n".encode_utf16() {
            big_endian.extend(unit.to_be_bytes());
        }
        std::fs::write(root.join("utf16be.md"), &big_endian).unwrap();
        std::fs::write(root.join("bare.md"), &utf16[2..]).unwrap();
        std::fs::write(root.join("barebe.md"), &big_endian[2..]).unwrap();
        std::fs::write(root.join("cut.md"), &utf16[..7]).unwrap();
        std::fs::write(
            root.join("latin1.md"),
            b"---\nmarfa_id: n2\ntitle: caf\xe9\n---\nbody\n",
        )
        .unwrap();
        let peer = Peer {
            root: root.clone(),
            listed_for: String::new(),
            remembered: false,
            upgradable: false,
            unanswered: false,
            root_dir: Some(Directory::open(&root).unwrap()),
            folder: None,
            members: OnceCell::new(),
            walked: OnceCell::new(),
            bound: OnceCell::new(),
            catalog: OnceCell::new(),
        };
        let walked = peer.walked();
        assert_eq!(walked.files.len(), 6);
        assert_eq!(
            walked.partial, None,
            "a file whose bytes are not text made the whole folder unreadable"
        );
        let id = |key: &str| {
            walked
                .files
                .iter()
                .find(|file| file.key == key)
                .and_then(|file| file.id.as_deref())
        };
        assert_eq!(
            id("utf16.md"),
            Some("n9"),
            "a file saved as UTF-16 hid the id that shows where it moved from"
        );
        assert_eq!(id("utf16be.md"), Some("n8"));
        assert_eq!(
            id("bare.md"),
            Some("n9"),
            "a file saved as UTF-16 with no mark hid the id that shows where it moved from"
        );
        assert_eq!(id("barebe.md"), Some("n8"));
        assert_eq!(id("cut.md"), None);
        assert_eq!(id("latin1.md"), Some("n2"));
    }

    #[cfg(unix)]
    #[test]
    fn a_file_the_system_will_not_read_still_leaves_the_other_folder_partial() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let root = dir.path().canonicalize().unwrap();
        let shut = root.join("shut.md");
        std::fs::write(&shut, "---\nmarfa_id: n3\n---\nbody\n").unwrap();
        let _sealed = crate::test_folders::locked(&shut, 0o000);
        let peer = Peer {
            root: root.clone(),
            listed_for: String::new(),
            remembered: false,
            upgradable: false,
            unanswered: false,
            root_dir: Some(Directory::open(&root).unwrap()),
            folder: None,
            members: OnceCell::new(),
            walked: OnceCell::new(),
            bound: OnceCell::new(),
            catalog: OnceCell::new(),
        };
        let partial = peer.walked().partial.clone();
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(
            partial.is_some(),
            "the witness: a file that cannot be read at all is doubt"
        );
    }

    #[test]
    fn a_line_past_the_limit_is_read_past_and_names_no_id() {
        let long = "x".repeat(LINE_LIMIT * 4);
        let id = |text: String| {
            let wide: Vec<u8> = std::iter::once(0xfeff)
                .chain(text.encode_utf16())
                .flat_map(u16::to_le_bytes)
                .collect();
            let narrow = id_of_reader(text.as_bytes()).unwrap();
            assert_eq!(id_of_reader(wide.as_slice()).unwrap(), narrow, "{text:.40}");
            narrow
        };
        // The witness: the id line after a long line is still read.
        assert_eq!(
            id(format!("---\nnote: {long}\nmarfa_id: n1\n---\n")).as_deref(),
            Some("n1")
        );
        assert_eq!(id(format!("---{long}\nmarfa_id: n1\n---\n")), None);
        assert_eq!(id(format!("---\nmarfa_id: {long}\n---\n")), None);
        let past = "a".repeat(300);
        assert_eq!(
            super::super::document::id_line(&format!("---\nmarfa_id: {past}\n---\n")),
            None
        );
        assert_eq!(id(format!("---\nmarfa_id: {past}\n---\n")), None);
    }

    #[test]
    fn a_byte_order_mark_does_not_hide_the_id() {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("plain.md");
        let marked = dir.path().join("marked.md");
        std::fs::write(&plain, "---\nmarfa_id: n1\n---\nbody\n").unwrap();
        std::fs::write(&marked, "\u{feff}---\nmarfa_id: n1\n---\nbody\n").unwrap();
        assert_eq!(id_of(&plain).as_deref(), Some("n1"));
        assert_eq!(id_of(&marked).as_deref(), Some("n1"));
    }
}
