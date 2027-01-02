use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    Captured, Folder, PullReport, StatusReport, Walked, elsewhere, heard, identity, state,
};
use crate::http::{Call, CallBody, Method};
use crate::{CoreError, Result, store};

pub(super) const META: &str = "folder_health";
const MAX_SAFE: u64 = 9_007_199_254_740_991;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Code {
    Conflict,
    Refused,
    CredentialRefused,
    Unreadable,
    HeldFile,
    Unavailable,
    RootGone,
    SettingsInvalid,
    Unwatched,
    Paused,
}

const FOLDER_COPY_NOT_FOUND: &str = "folder_copy_not_found";

/// What became of this copy's status report on the folder's server when the folder's state was removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopyReport {
    /// The server no longer holds the report of `copy`.
    Withdrawn { copy: String },
    /// The server held no report of this copy.
    NoneHeld,
    /// The server may still hold the report of `copy`, for `reason`; `marfa folders withdraw` drops it.
    Kept { copy: String, reason: String },
}

impl CopyReport {
    /// The copy's `folder_store_id`, where the server held or may hold its report.
    pub fn copy(&self) -> Option<&str> {
        match self {
            CopyReport::Withdrawn { copy } | CopyReport::Kept { copy, .. } => Some(copy),
            CopyReport::NoneHeld => None,
        }
    }

    /// Why the server may still hold the report.
    pub fn kept_because(&self) -> Option<&str> {
        match self {
            CopyReport::Kept { reason, .. } => Some(reason),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Problem {
    pub(super) code: Code,
    pub(super) count: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Snapshot {
    pub(super) last_success_at: Option<String>,
    pub(super) pending_uploads: u64,
    pub(super) pending_downloads: u64,
    pub(super) paused_removals: u64,
    pub(super) first_sync_waiting: bool,
    pub(super) problems: Vec<Problem>,
}

#[cfg(test)]
impl Snapshot {
    pub(super) fn succeeded(at: &str) -> Snapshot {
        Snapshot {
            last_success_at: Some(at.into()),
            ..Snapshot::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Report {
    folder_store_id: String,
    sequence: u64,
    #[serde(flatten)]
    snapshot: Snapshot,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct State {
    sequence: u64,
    pending: Option<Report>,
    observed: Option<Snapshot>,
    last_success_at: Option<String>,
    downloads: u64,
    download_problems: Vec<Problem>,
    failures: u32,
    retry_at: u64,
}

#[derive(Deserialize)]
struct Withdrawal {
    remaining: u64,
}

#[derive(Debug, Deserialize)]
struct Ack {
    sequence: u64,
    received_at: String,
    accepted: bool,
}

impl State {
    fn load(conn: &rusqlite::Connection) -> Result<Self> {
        let state: Self = store::meta_get(conn, META)?
            .map(|json| serde_json::from_str(&json))
            .transpose()?
            .unwrap_or_default();
        if state.sequence > MAX_SAFE
            || state
                .pending
                .as_ref()
                .is_some_and(|report| report.sequence == 0 || report.sequence > state.sequence)
        {
            return Err(CoreError::Invalid(
                "invalid saved folder health sequence".into(),
            ));
        }
        Ok(state)
    }

    fn save(&self, conn: &rusqlite::Connection) -> Result<()> {
        store::meta_set(conn, META, &serde_json::to_string(self)?)
    }
}

pub(super) fn last_success_at(conn: &rusqlite::Connection) -> Option<String> {
    State::load(conn).ok()?.last_success_at
}

impl State {
    fn reserve(&mut self, id: &str, snapshot: Snapshot, refresh: bool) -> Result<()> {
        if !refresh
            && self.observed.as_ref() == Some(&snapshot)
            && self
                .pending
                .as_ref()
                .is_none_or(|pending| pending.sequence == self.sequence)
        {
            return Ok(());
        }
        let sequence = self
            .sequence
            .checked_add(1)
            .filter(|next| *next <= MAX_SAFE)
            .ok_or_else(|| CoreError::Invalid("folder health sequence is exhausted".into()))?;
        self.sequence = sequence;
        self.observed = Some(snapshot.clone());
        self.pending = Some(Report {
            folder_store_id: id.into(),
            sequence,
            snapshot,
        });
        Ok(())
    }

    fn acknowledge(&mut self, sent: &Report, ack: &Ack) -> Result<()> {
        if ack.sequence == 0
            || ack.sequence > MAX_SAFE
            || ack.sequence < sent.sequence
            || !valid_time(&ack.received_at)
            || (ack.accepted && ack.sequence != sent.sequence)
        {
            return Err(CoreError::Invalid("invalid folder health receipt".into()));
        }
        self.sequence = self.sequence.max(ack.sequence);
        if self
            .pending
            .as_ref()
            .is_none_or(|pending| pending.sequence != sent.sequence)
        {
            return Ok(());
        }
        if ack.accepted {
            self.pending = None;
        }
        self.failures = 0;
        self.retry_at = 0;
        Ok(())
    }

    fn failed(&mut self, error: &CoreError) {
        let backoff = 1_u64 << self.failures.min(5);
        let wait = error
            .retry_after()
            .unwrap_or(Duration::from_secs(backoff.min(30)));
        self.failures = self.failures.saturating_add(1);
        self.retry_at = millis().saturating_add(wait.as_millis().min(u64::MAX as u128) as u64);
    }
}

fn valid_time(time: &str) -> bool {
    marfa_rules::time::rfc3339(time, "received_at").is_ok()
}

fn millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}

fn count(value: usize) -> u64 {
    (value as u64).min(MAX_SAFE)
}

fn problem_of(flag: &str) -> Option<Code> {
    match flag {
        "removal"
        | "query"
        | "gone"
        | "put_back"
        | super::COPIED
        | super::status::LEFT_IN_PLACE => None,
        "refused" | "default_edge_refused" => Some(Code::Refused),
        "credential_refused" => Some(Code::CredentialRefused),
        "encoding" | "unreadable" => Some(Code::Unreadable),
        _ => Some(Code::HeldFile),
    }
}

fn local_snapshot(status: &StatusReport) -> Snapshot {
    let mut problems = BTreeMap::new();
    for file in &status.files {
        if file.flag == Some("unreadable")
            && status.directories.iter().any(|entry| {
                entry.flag == "unreadable"
                    && (entry.path.is_empty()
                        || file
                            .path
                            .strip_prefix(&entry.path)
                            .is_some_and(|rest| rest.starts_with('/')))
            })
        {
            continue;
        }
        // The server has the text of a file flagged for its links alone.
        if file.flag == Some("edges") && file.status != "held" {
            continue;
        }
        if let Some(code) = file.flag.and_then(problem_of) {
            *problems.entry(code).or_insert(0) += 1;
        }
    }
    for directory in &status.directories {
        match directory.flag {
            "unreadable" => *problems.entry(Code::Unreadable).or_insert(0) += 1,
            "gone" => *problems.entry(Code::HeldFile).or_insert(0) += 1,
            _ => {}
        }
    }
    Snapshot {
        pending_uploads: count(
            status
                .files
                .iter()
                .filter(|file| file.status == "waiting" && file.flag != Some("put_back"))
                .count(),
        ),
        paused_removals: count(status.paused.disk.saturating_add(status.paused.pull)),
        first_sync_waiting: status.first_sync.is_some(),
        problems: problems
            .into_iter()
            .map(|(code, count)| Problem { code, count })
            .collect(),
        ..Snapshot::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Local {
    snapshot: Snapshot,
    inventory_complete: bool,
}

impl Local {
    fn of(status: &StatusReport) -> Local {
        Local {
            snapshot: local_snapshot(status),
            inventory_complete: status.inventory_complete(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Inputs {
    store: [u8; 32],
    disk: [u8; 32],
}

struct Observing<'a> {
    reuse: bool,
    complete: bool,
    refresh: bool,
    pull: Option<&'a PullReport>,
    error: Option<&'a CoreError>,
    settings_problem: bool,
}

#[derive(Debug)]
pub(super) struct Computed {
    inputs: Inputs,
    local: Local,
    conflicts: u64,
}

/// How near a file's modification time may be to the start of the scan that
/// read it before a later change of the same size can leave the time as it
/// was: the coarsest a file system keeps one (FAT, to two seconds).
const RACILY_CLEAN: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Debug, Clone)]
pub(super) struct LastRead {
    pub(super) identity: Option<String>,
    stat: String,
    pub(super) hash: String,
}

impl LastRead {
    pub(super) fn of(
        captured: &Captured,
        stat: &str,
        hash: &str,
        began: std::time::SystemTime,
    ) -> Option<LastRead> {
        let metadata = captured.metadata.borrow();
        let settled = metadata.modified().ok().is_some_and(|modified| {
            began
                .duration_since(modified)
                .is_ok_and(|age| age >= RACILY_CLEAN)
        });
        settled.then(|| LastRead {
            identity: identity::of(&metadata).map(|found| found.key()),
            stat: stat.to_string(),
            hash: hash.to_string(),
        })
    }
}

pub(super) struct Found<'a> {
    captured: Option<&'a Captured>,
    later: Option<(&'a Folder, &'a str)>,
    hash: Option<std::result::Result<String, String>>,
    read: std::cell::OnceCell<Option<std::io::Result<Vec<u8>>>>,
}

impl<'a> Found<'a> {
    pub(super) fn of(folder: &Folder, key: &str, captured: Option<&'a Captured>) -> Found<'a> {
        let found = Found {
            captured,
            later: None,
            hash: None,
            read: std::cell::OnceCell::new(),
        };
        let Some(captured) = captured else {
            return found;
        };
        if let Some(hash) = folder.last_read_hash(key, captured) {
            return Found {
                hash: Some(Ok(hash)),
                ..found
            };
        }
        let hash = found.read().map(|read| match read {
            Ok(bytes) => Ok(state::hash(bytes)),
            Err(error) => Err(error.to_string()),
        });
        Found { hash, ..found }
    }

    pub(super) fn unchanged(folder: &'a Folder, key: &'a str, hash: &str) -> Found<'a> {
        Found {
            captured: None,
            later: Some((folder, key)),
            hash: Some(Ok(hash.to_string())),
            read: std::cell::OnceCell::new(),
        }
    }

    pub(super) fn hash(&self) -> Option<&str> {
        self.hash.as_ref()?.as_deref().ok()
    }

    fn read(&self) -> Option<&std::io::Result<Vec<u8>>> {
        self.read
            .get_or_init(|| {
                #[cfg(test)]
                if self.captured.is_some() || self.later.is_some() {
                    tests::FILES_READ.with(|read| read.set(read.get() + 1));
                }
                match (self.captured, self.later) {
                    (Some(captured), _) => Some(captured.read()),
                    (None, Some((folder, key))) => folder.read_unchanged(key),
                    (None, None) => None,
                }
            })
            .as_ref()
    }

    pub(super) fn bytes(&self) -> Option<&[u8]> {
        self.read()?.as_ref().ok().map(Vec::as_slice)
    }

    fn digest(&self) -> [u8; 32] {
        let mut digest = Sha256::new();
        match &self.hash {
            Some(Ok(hash)) => {
                digest.update([1]);
                part(&mut digest, hash.as_bytes());
            }
            Some(Err(error)) => {
                digest.update([2]);
                part(&mut digest, error.as_bytes());
            }
            None => digest.update([0]),
        }
        digest.finalize().into()
    }
}

#[derive(Default)]
pub(super) struct Reads {
    files: HashMap<PathBuf, [u8; 32]>,
    disk: Option<[u8; 32]>,
}

impl Reads {
    pub(super) fn note(&mut self, path: &Path, found: &Found<'_>) {
        self.files.insert(path.to_path_buf(), found.digest());
    }

    pub(super) fn finish(&mut self, folder: &Folder, walked: &Walked) {
        let files = &mut self.files;
        self.disk = folder.disk_input(walked, |path, key, captured| {
            files
                .remove(path)
                .unwrap_or_else(|| Found::of(folder, key, captured).digest())
        });
    }
}

pub(super) fn part(digest: &mut Sha256, bytes: &[u8]) {
    digest.update((bytes.len() as u64).to_le_bytes());
    digest.update(bytes);
}

fn observed_downloads(pull: &PullReport) -> (u64, Vec<Problem>) {
    let mut pending = HashSet::new();
    let mut blocked = HashSet::new();
    for file in &pull.flagged {
        if matches!(
            file.flag,
            "unwritten" | "absent" | "outside" | "unsuited" | "busy"
        ) {
            let identity = file.item.as_deref().unwrap_or(&file.path);
            pending.insert(identity);
            if !matches!(file.flag, "absent" | "busy") {
                blocked.insert(identity);
            }
        }
    }
    let problems = if blocked.is_empty() {
        Vec::new()
    } else {
        vec![Problem {
            code: Code::HeldFile,
            count: count(blocked.len()),
        }]
    };
    (count(pending.len()), problems)
}

impl Folder {
    pub(super) fn observed_health(&self) -> Option<Snapshot> {
        State::load(&*self.core.conn().ok()?).ok()?.observed
    }

    pub(super) fn health_observe(
        &self,
        complete: bool,
        refresh: bool,
        pull: Option<&PullReport>,
        error: Option<&CoreError>,
        settings_problem: bool,
    ) {
        let observing = Observing {
            reuse: false,
            complete,
            refresh,
            pull,
            error,
            settings_problem,
        };
        let _ = self.health_observe_inner(observing);
    }

    pub(super) fn health_observe_reusing(
        &self,
        complete: bool,
        refresh: bool,
        pull: Option<&PullReport>,
        error: Option<&CoreError>,
        settings_problem: bool,
    ) {
        let observing = Observing {
            reuse: true,
            complete,
            refresh,
            pull,
            error,
            settings_problem,
        };
        let _ = self.health_observe_inner(observing);
    }

    fn health_observe_inner(&self, observing: Observing<'_>) -> Result<()> {
        let Observing {
            reuse,
            complete,
            refresh,
            pull,
            error,
            settings_problem,
        } = observing;
        let hydrating = matches!(error, Some(CoreError::HydrationIncomplete));
        let complete = complete && !hydrating;
        let id = elsewhere::store_id(&self.core)?;
        let previous = State::load(&*self.core.conn()?)?.observed;
        let (status, conflicts) = self.health_status(reuse);
        let known = status.is_ok();
        let status_hydrating = matches!(status, Err(CoreError::HydrationIncomplete));
        let inventory_complete = status
            .as_ref()
            .is_ok_and(|status| status.inventory_complete);
        let mut snapshot = match status {
            Ok(status) => status.snapshot,
            Err(_) => {
                let mut snapshot = previous.clone().unwrap_or_default();
                snapshot.problems.retain(|problem| {
                    !matches!(
                        problem.code,
                        Code::Unavailable | Code::Unwatched | Code::Paused
                    )
                });
                snapshot.first_sync_waiting = self
                    .awaiting_confirmation()
                    .unwrap_or(snapshot.first_sync_waiting);
                let code = if self.root_gone().is_some() {
                    Some(Code::RootGone)
                } else if status_hydrating {
                    None
                } else {
                    Some(Code::SettingsInvalid)
                };
                if let Some(code) = code {
                    snapshot.problems.retain(|problem| {
                        !matches!(problem.code, Code::RootGone | Code::SettingsInvalid)
                    });
                    snapshot.problems.push(Problem { code, count: 1 });
                }
                snapshot
            }
        };
        if !inventory_complete && let Some(previous) = &previous {
            snapshot.pending_uploads = snapshot.pending_uploads.max(previous.pending_uploads);
        }
        if let Ok(conflicts) = conflicts {
            snapshot
                .problems
                .retain(|problem| problem.code != Code::Conflict);
            if conflicts > 0 {
                snapshot.problems.push(Problem {
                    code: Code::Conflict,
                    count: conflicts,
                });
            }
        }
        let conn = self.core.conn()?;
        let mut state = State::load(&conn)?;
        if let Some(pull) = pull {
            if pull.root_gone.is_none() {
                (state.downloads, state.download_problems) = observed_downloads(pull);
            }
            if pull.root_gone.is_some()
                && !snapshot.problems.iter().any(|p| p.code == Code::RootGone)
            {
                snapshot.problems.push(Problem {
                    code: Code::RootGone,
                    count: 1,
                });
            }
        }
        snapshot.pending_downloads = state.downloads;
        if known {
            snapshot.problems.extend(state.download_problems.clone());
        }
        if settings_problem {
            snapshot.problems.push(Problem {
                code: Code::SettingsInvalid,
                count: 1,
            });
        }
        if super::paused(&conn).unwrap_or(false) {
            snapshot.problems.push(Problem {
                code: Code::Paused,
                count: 1,
            });
        }
        let unwatched = self.unwatched.load(Ordering::SeqCst);
        if unwatched > 0 {
            snapshot.problems.push(Problem {
                code: Code::Unwatched,
                count: count(unwatched),
            });
        }
        if heard::unavailable(&conn).unwrap_or(false) {
            snapshot.problems.push(Problem {
                code: Code::Unavailable,
                count: 1,
            });
        }
        if matches!(error, Some(CoreError::Unauthorized { .. })) {
            snapshot.problems.push(Problem {
                code: Code::CredentialRefused,
                count: 1,
            });
        }
        if !complete && let Some(previous) = &state.observed {
            let refused = |problem: &&Problem| problem.code == Code::CredentialRefused;
            snapshot
                .problems
                .extend(previous.problems.iter().filter(refused).cloned());
        }
        let mut problems = BTreeMap::new();
        for problem in snapshot.problems {
            let entry = problems.entry(problem.code).or_insert(0_u64);
            *entry = if matches!(
                problem.code,
                Code::Unavailable
                    | Code::CredentialRefused
                    | Code::RootGone
                    | Code::SettingsInvalid
                    | Code::Paused
            ) {
                1
            } else {
                entry.saturating_add(problem.count).min(MAX_SAFE)
            };
        }
        snapshot.problems = problems
            .into_iter()
            .map(|(code, count)| Problem { code, count })
            .collect();
        if complete
            && inventory_complete
            && snapshot.pending_uploads == 0
            && snapshot.pending_downloads == 0
            && snapshot.paused_removals == 0
            && !snapshot.first_sync_waiting
            && snapshot.problems.is_empty()
        {
            state.last_success_at = Some(store::now_iso());
        }
        snapshot.last_success_at = state.last_success_at.clone();
        state.reserve(&id, snapshot, refresh)?;
        state.save(&conn)
    }

    fn current_conflicts(&self) -> Result<u64> {
        let conn = self.core.conn()?;
        let read = conn.unchecked_transaction()?;
        let empty: bool = read.query_row(
            "SELECT NOT EXISTS (SELECT 1 FROM folder_files)
               AND NOT EXISTS (SELECT 1 FROM folder_carried)",
            [],
            |row| row.get(0),
        )?;
        if empty {
            return Ok(0);
        }
        store::refuse_unless_usable(&read)?;
        let sources = {
            let mut statement = read.prepare(
                "WITH held AS (SELECT item_id FROM folder_files
                               UNION ALL SELECT item_id FROM folder_carried)
                 SELECT DISTINCT from_id FROM edges WHERE edge_type = ?1
                 AND (from_id IN (SELECT item_id FROM held)
                      OR to_id IN (SELECT item_id FROM held))",
            )?;
            statement
                .query_map([crate::CONFLICTED_COPY_EDGE], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?
        };
        let copies = store::items_by_ids(&read, &sources)?
            .into_iter()
            .filter(|item| {
                item.state != crate::model::ItemState::Trashed
                    && item
                        .tags
                        .iter()
                        .any(|tag| tag == crate::CONFLICTED_COPY_TAG)
            })
            .count();
        read.commit()?;
        Ok(count(copies))
    }

    fn health_status(&self, reuse: bool) -> (Result<Local>, Result<u64>) {
        let compute = |reads: Option<&mut Reads>, walked: Option<Walked>| {
            #[cfg(test)]
            tests::STATUS_COMPUTED.with(|computed| computed.set(computed.get() + 1));
            (
                self.status_reading(reads, walked)
                    .map(|status| Local::of(&status)),
                self.current_conflicts(),
            )
        };
        if !reuse {
            return compute(None, None);
        }
        if let Some(walked) = self.inventory_walked() {
            *self.health_status.lock().expect("health status lock") = None;
            return compute(None, Some(walked));
        }
        let kept = self
            .health_status
            .lock()
            .expect("health status lock")
            .take();
        let mut walked = None;
        if let Some(kept) = kept
            && let Some((inputs, walk)) = self.status_inputs()
        {
            if inputs == kept.inputs {
                let reused = (Ok(kept.local.clone()), Ok(kept.conflicts));
                *self.health_status.lock().expect("health status lock") = Some(kept);
                return reused;
            }
            walked = Some(walk);
        }
        let writes = self.store_writes();
        let store = self.store_input();
        let mut reads = Reads::default();
        let (local, conflicts) = compute(Some(&mut reads), walked);
        // The status reads the store in several steps, so a write could land
        // and be undone between them and leave the store reading as it did.
        // Neither count can return to a value it had.
        let unwritten = writes.is_some() && self.store_writes() == writes;
        *self.health_status.lock().expect("health status lock") =
            match (unwritten, store, reads.disk, &local, &conflicts) {
                (true, Some(store), Some(disk), Ok(local), Ok(conflicts)) => Some(Computed {
                    inputs: Inputs { store, disk },
                    local: local.clone(),
                    conflicts: *conflicts,
                }),
                _ => None,
            };
        (local, conflicts)
    }

    fn status_inputs(&self) -> Option<(Inputs, Walked)> {
        if self.root_gone().is_some() {
            return None;
        }
        let store = self.store_input()?;
        let walked = self.walked(&self.settings().ok()?.lists().ok()?);
        let disk = self.disk_input(&walked, |_, key, captured| {
            Found::of(self, key, captured).digest()
        })?;
        Some((Inputs { store, disk }, walked))
    }

    pub(super) fn forget_read(&self, key: &str) {
        self.last_reads.lock().expect("last reads lock").remove(key);
    }

    fn last_read_hash(&self, key: &str, captured: &Captured) -> Option<String> {
        let metadata = captured.metadata.borrow();
        let stat = super::stat_metadata(&metadata)?;
        let identity = identity::of(&metadata).map(|found| found.key());
        let last = self.last_reads.lock().expect("last reads lock");
        last.get(key)
            .filter(|last| {
                last.identity.is_some() && last.identity == identity && last.stat == stat
            })
            .map(|last| last.hash.clone())
    }

    fn store_input(&self) -> Option<[u8; 32]> {
        let conn = self.core.conn().ok()?;
        let read = conn.unchecked_transaction().ok()?;
        if state::every_bound(&read)
            .ok()?
            .iter()
            .any(|row| row.writes.landing.is_some())
        {
            return None;
        }
        let mut digest = Sha256::new();
        digest.update(state::record_digest(&read).ok()?);
        let mut statement = read
            .prepare("SELECT key, value FROM meta WHERE key NOT IN (?1, ?2, ?3) ORDER BY key")
            .ok()?;
        let unread = [META, super::watch::SEND_AGAIN_AT, heard::META_UNAVAILABLE];
        let mut rows = statement.query(unread).ok()?;
        while let Some(row) = rows.next().ok()? {
            part(&mut digest, row.get_ref(0).ok()?.as_bytes().ok()?);
            part(&mut digest, row.get_ref(1).ok()?.as_bytes().ok()?);
        }
        drop(rows);
        drop(statement);
        read.commit().ok()?;
        Some(digest.finalize().into())
    }

    fn disk_input(
        &self,
        walked: &Walked,
        mut read: impl FnMut(&PathBuf, &str, Option<&Captured>) -> [u8; 32],
    ) -> Option<[u8; 32]> {
        let mut digest = Sha256::new();
        for path in &walked.files {
            let key = identity::relative(&self.root, path).ok()?;
            part(&mut digest, key.as_bytes());
            let captured = walked.opened.get(path);
            let identity = captured
                .and_then(|captured| identity::of(&captured.metadata.borrow()))
                .or_else(|| walked.unread.get(path).copied());
            part(
                &mut digest,
                identity
                    .map(|identity| identity.key())
                    .unwrap_or_default()
                    .as_bytes(),
            );
            digest.update(read(path, &key, captured));
        }
        digest.update([0xff]);
        for directory in &walked.directories {
            part(&mut digest, directory.path.as_bytes());
            part(&mut digest, directory.flag.as_bytes());
            part(&mut digest, directory.reason.as_bytes());
        }
        Some(digest.finalize().into())
    }

    fn store_writes(&self) -> Option<(i64, i64)> {
        let conn = self.core.conn().ok()?;
        let others = store::data_version(&conn).ok()?;
        let own = conn
            .query_row("SELECT total_changes()", [], |row| row.get(0))
            .ok()?;
        Some((others, own))
    }

    fn health_refresh_for_receipt(&self, floor: u64) -> Result<()> {
        let current = State::load(&*self.core.conn()?)?;
        if current
            .pending
            .as_ref()
            .is_none_or(|pending| pending.sequence > floor)
        {
            return Ok(());
        }
        let settings = current.observed.as_ref().is_some_and(|snapshot| {
            snapshot
                .problems
                .iter()
                .any(|p| p.code == Code::SettingsInvalid)
        });
        self.health_observe_inner(Observing {
            reuse: false,
            complete: false,
            refresh: true,
            pull: None,
            error: None,
            settings_problem: settings,
        })
    }

    pub(super) fn health_send(&self) {
        if self.heard_anew(false) && self.health_hears_server().is_err() {
            self.heard_anew(true);
        }
        let _ = self.health_send_inner();
    }

    // While a watch rests or waits nothing observes the folder, and the server can go away or come back.
    fn health_hears_server(&self) -> Result<()> {
        let id = elsewhere::store_id(&self.core)?;
        let conn = self.core.conn()?;
        let unavailable = heard::unavailable(&conn)?;
        let mut state = State::load(&conn)?;
        let Some(mut snapshot) = state.observed.clone() else {
            return Ok(());
        };
        let away = Problem {
            code: Code::Unavailable,
            count: 1,
        };
        match (snapshot.problems.contains(&away), unavailable) {
            (false, true) => snapshot.problems.push(away),
            (true, false) => snapshot.problems.retain(|problem| *problem != away),
            _ => return Ok(()),
        }
        snapshot.problems.sort_by_key(|problem| problem.code);
        state.reserve(&id, snapshot, false)?;
        state.save(&conn)
    }

    fn health_send_inner(&self) -> Result<()> {
        if !store::hydrated(&*self.core.conn()?)? {
            return Ok(());
        }
        let current = State::load(&*self.core.conn()?)?;
        if current.retry_at > millis() {
            return Ok(());
        }
        if current
            .pending
            .as_ref()
            .is_some_and(|pending| pending.sequence < current.sequence)
        {
            self.health_refresh_for_receipt(current.sequence)?;
        }
        let sent = {
            let conn = self.core.conn()?;
            let state = State::load(&conn)?;
            if state.retry_at > millis() {
                return Ok(());
            }
            let Some(report) = state.pending else {
                return Ok(());
            };
            report
        };
        let result = (|| {
            let body = serde_json::to_string(&sent)?;
            let http = self.core.http()?.for_reporting()?;
            let reply = crate::catch_up::write_naming_instance(&self.core, &http, |http| {
                let reply = http.call(Call {
                    method: Method::Put,
                    segments: &["folders", &self.folder, "status"],
                    params: &[],
                    headers: &[],
                    body: CallBody::Json(&body),
                    credential: true,
                    stream: false,
                })?;
                if !(200..300).contains(&reply.status) {
                    return Err(http.refused(
                        reply.status,
                        reply.contract.is_some(),
                        &reply.body,
                        reply.retry_after_seconds,
                        reply.request_id,
                    ));
                }
                Ok(reply)
            })?;
            let ack: Ack = serde_json::from_str(&reply.body)?;
            {
                let conn = self.core.conn()?;
                let mut state = State::load(&conn)?;
                state.acknowledge(&sent, &ack)?;
                state.save(&conn)?;
            }
            if !ack.accepted {
                self.health_refresh_for_receipt(ack.sequence)?;
            }
            Ok(())
        })();
        if let Err(error) = &result {
            let conn = self.core.conn()?;
            let mut state = State::load(&conn)?;
            state.failed(error);
            state.save(&conn)?;
        }
        result
    }

    /// Asks the folder's server to drop this copy's status report, unless
    /// `another_instance` answers there, which holds no report of it.
    pub(super) fn withdraw_report(&self, another_instance: bool) -> CopyReport {
        let Some(copy) = elsewhere::listed_store(&self.core) else {
            return CopyReport::NoneHeld;
        };
        if another_instance {
            return CopyReport::Kept {
                copy,
                reason: "another Marfa instance answers at the folder's server".into(),
            };
        }
        let asked = (|| {
            let reply =
                crate::catch_up::write_naming_instance(&self.core, self.core.http()?, |http| {
                    let reply = http.call(Call {
                        method: Method::Delete,
                        segments: &["folders", &self.folder, "status", &copy],
                        params: &[],
                        headers: &[],
                        body: CallBody::None,
                        credential: true,
                        stream: false,
                    })?;
                    if (200..300).contains(&reply.status) {
                        return Ok(reply);
                    }
                    Err(http.refused(
                        reply.status,
                        reply.contract.is_some(),
                        &reply.body,
                        reply.retry_after_seconds,
                        reply.request_id,
                    ))
                })?;
            Ok::<_, CoreError>(serde_json::from_str::<Withdrawal>(&reply.body)?.remaining)
        })();
        match asked {
            Ok(0) => CopyReport::Withdrawn { copy },
            Ok(remaining) => CopyReport::Kept {
                copy,
                reason: match remaining {
                    1 => "another sign-in's report of it remains".to_string(),
                    _ => format!("{remaining} other sign-ins' reports of it remain"),
                } + ", which only a credential that writes `system.folder` withdraws",
            },
            Err(CoreError::NotFound {
                code,
                server: Some(_),
                ..
            }) if code == FOLDER_COPY_NOT_FOUND => CopyReport::NoneHeld,
            Err(error) => CopyReport::Kept {
                copy,
                reason: error.to_string(),
            },
        }
    }

    pub(super) fn health_follow(&self, ended: &AtomicBool) {
        while !ended.load(Ordering::SeqCst) {
            self.health_send();
            super::watch::park_unless(ended, Duration::from_secs(1));
        }
    }
}

#[cfg(test)]
pub(in crate::folder) mod tests {
    use super::super::{FileStatus, Flagged, Paused};
    use super::*;

    thread_local! {
        pub(super) static STATUS_COMPUTED: std::cell::Cell<usize> =
            const { std::cell::Cell::new(0) };
    }

    thread_local! {
        pub(super) static FILES_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    fn status_computed() -> usize {
        STATUS_COMPUTED.with(|computed| computed.replace(0))
    }

    fn files_read() -> usize {
        FILES_READ.with(|read| read.replace(0))
    }

    pub(in crate::folder) fn status_both_ways(folder: &Folder) -> Option<(String, String)> {
        folder.inventory_walked()?;
        let scoped = folder.health_status(true).0.unwrap();
        let walked = folder.health_status(false).0.unwrap();
        Some((format!("{scoped:?}"), format!("{walked:?}")))
    }

    pub(in crate::folder) fn aged(path: &std::path::Path) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(60))
            .unwrap();
    }

    #[test]
    fn a_status_after_a_scan_takes_the_files_it_read_from_the_scan() {
        let names = ["a.md", "b.md", "c.md", "d.md", "e.md"];
        let (dir, folder, server, mut passes) = super::super::test_support::watched_notes(&names);
        for name in names {
            aged(&dir.path().join(name));
        }
        std::fs::write(dir.path().join("big.bin"), vec![7u8; 200_000]).unwrap();
        aged(&dir.path().join("big.bin"));
        folder.scan().unwrap();
        super::super::test_support::landed(&folder, "big.bin");
        folder
            .core
            .conn()
            .unwrap()
            .execute("DELETE FROM queue", [])
            .unwrap();
        super::super::test_support::settle(&folder, &mut passes);
        std::thread::sleep(std::time::Duration::from_millis(400));
        passes.run(&folder, true).unwrap();
        drop(server);
        for (full, name) in [(true, "a.md"), (false, "b.md")] {
            let path = dir.path().join(name);
            let text = std::fs::read_to_string(&path).unwrap();
            std::fs::write(&path, format!("{text}\nedited\n")).unwrap();
            aged(&path);
            status_computed();
            files_read();
            passes.run(&folder, full).unwrap();
            assert!(status_computed() > 0, "{name}: the pass reused the status");
            assert_eq!(
                files_read(),
                0,
                "{name}: the status read files the scan had read"
            );
            let observed = folder.observed_health().unwrap();
            let waiting = if full { 1 } else { 2 };
            assert_eq!(observed.pending_uploads, waiting, "{name}: {observed:?}");

            // The witness: with nothing kept from the scan, the status reads every file, and finds what it took from the scan.
            let (taken, _) = folder.health_status(false);
            assert_eq!(files_read(), 0);
            folder.last_reads.lock().unwrap().clear();
            let (read, _) = folder.health_status(false);
            assert_eq!(files_read(), names.len() + 1, "{name}");
            assert_eq!(taken.unwrap(), read.unwrap(), "{name}");
            status_computed();
            passes.run(&folder, true).unwrap();
        }
    }

    #[test]
    fn a_status_reads_again_a_file_modified_as_the_scan_read_it() {
        let (dir, folder, _server, mut passes) =
            super::super::test_support::watched_notes(&["a.md", "b.md"]);
        passes.run(&folder, true).unwrap();
        files_read();
        let (racy, _) = folder.health_status(false);
        assert_eq!(
            files_read(),
            2,
            "the status took a racily clean file's hash"
        );

        // The witness: once their times are a minute old, a full pass keeps the hashes it read and the status reads no file.
        for name in ["a.md", "b.md"] {
            aged(&dir.path().join(name));
        }
        passes.run(&folder, true).unwrap();
        files_read();
        let (aged, _) = folder.health_status(false);
        assert_eq!(files_read(), 0);
        assert_eq!(racy.unwrap(), aged.unwrap());
    }

    fn reuses_what_it_would_compute(folder: &Folder) {
        let (reused_local, reused_conflicts) = folder.health_status(true);
        assert_eq!(status_computed(), 0, "the status was not reused");
        let (local, conflicts) = folder.health_status(false);
        assert_eq!(status_computed(), 1);
        assert_eq!(reused_local.unwrap(), local.unwrap());
        assert_eq!(reused_conflicts.unwrap(), conflicts.unwrap());
    }

    fn observed_both_ways(folder: &Folder, complete: bool) -> (Snapshot, Snapshot) {
        let before = State::load(&folder.core.conn().unwrap()).unwrap();
        folder.health_observe_reusing(complete, true, None, None, false);
        let reused = folder.observed_health().unwrap();
        assert_eq!(status_computed(), 0, "the status was not reused");
        before.save(&folder.core.conn().unwrap()).unwrap();
        folder.health_observe(complete, true, None, None, false);
        let computed = folder.observed_health().unwrap();
        assert_eq!(status_computed(), 1);
        let stamped = |mut snapshot: Snapshot| {
            snapshot.last_success_at = snapshot.last_success_at.map(|_| String::new());
            snapshot
        };
        (stamped(reused), stamped(computed))
    }

    fn problem(snapshot: &Snapshot, code: Code) -> Option<u64> {
        snapshot
            .problems
            .iter()
            .find(|problem| problem.code == code)
            .map(|problem| problem.count)
    }

    #[test]
    fn a_quiet_full_watch_pass_reuses_the_status_and_one_after_an_edit_does_not() {
        let (dir, folder, server, mut passes) =
            super::super::test_support::watched_notes(&["a.md", "b.md"]);
        passes.run(&folder, true).unwrap();
        status_computed();
        passes.run(&folder, true).unwrap();
        assert_eq!(
            status_computed(),
            0,
            "a quiet full pass computed the status"
        );
        reuses_what_it_would_compute(&folder);

        // The witness: a full pass after the file changed computes it again; the server is gone, so the edit stays to be sent.
        drop(server);
        let path = dir.path().join("a.md");
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("{text}\nedited\n")).unwrap();
        passes.run(&folder, true).unwrap();
        assert!(
            status_computed() > 0,
            "the full pass after an edit reused it"
        );
        let edited = folder.observed_health().unwrap();
        assert_eq!(edited.pending_uploads, 1, "{edited:?}");
        reuses_what_it_would_compute(&folder);
    }

    #[test]
    fn a_full_watch_pass_counts_a_conflicted_copy_that_appeared() {
        let (_dir, folder, _server, mut passes) =
            super::super::test_support::watched_notes(&["a.md", "b.md"]);
        passes.run(&folder, true).unwrap();
        passes.run(&folder, true).unwrap();
        status_computed();
        assert_eq!(
            problem(&folder.observed_health().unwrap(), Code::Conflict),
            None
        );

        {
            let conn = folder.core.conn().unwrap();
            let original = state::bound_at(&conn, "a.md").unwrap().unwrap().item_id;
            let copy = state::bound_at(&conn, "b.md").unwrap().unwrap().item_id;
            store::add_tags(&conn, &copy, &[crate::CONFLICTED_COPY_TAG.into()]).unwrap();
            store::upsert_edge(
                &conn,
                &store::testing::wire_edge(
                    "derivation",
                    &copy,
                    &original,
                    crate::CONFLICTED_COPY_EDGE,
                ),
            )
            .unwrap();
        }
        passes.run(&folder, true).unwrap();
        assert!(status_computed() > 0);
        assert_eq!(
            problem(&folder.observed_health().unwrap(), Code::Conflict),
            Some(1)
        );
        reuses_what_it_would_compute(&folder);

        passes.run(&folder, true).unwrap();
        assert_eq!(
            status_computed(),
            0,
            "a quiet full pass computed the status"
        );
        assert_eq!(
            problem(&folder.observed_health().unwrap(), Code::Conflict),
            Some(1)
        );
    }

    #[test]
    fn a_reused_status_records_the_server_unreachable_and_then_reachable() {
        let (_dir, folder, _server, mut passes) =
            super::super::test_support::watched_notes(&["a.md"]);
        passes.run(&folder, true).unwrap();
        passes.run(&folder, true).unwrap();
        status_computed();

        let unreachable = CoreError::Network("unavailable".into());
        folder.heard_failing(&unreachable);
        let (reused, computed) = observed_both_ways(&folder, false);
        assert_eq!(reused, computed);
        assert_eq!(problem(&reused, Code::Unavailable), Some(1), "{reused:?}");

        folder.heard_well();
        let (reused, computed) = observed_both_ways(&folder, true);
        assert_eq!(reused, computed);
        assert_eq!(problem(&reused, Code::Unavailable), None, "{reused:?}");
        assert!(reused.last_success_at.is_some(), "{reused:?}");
    }

    #[cfg(debug_assertions)]
    fn computed_across(
        folder: &Folder,
        path: &Path,
        change: impl FnOnce(),
        undo: impl FnOnce(),
    ) -> Local {
        *folder.health_status.lock().unwrap() = None;
        let before = &format!("folder-status:{}", folder.root.display());
        let read = &format!("folder-status-read:{}", path.display());
        let reach = |point: &str| {
            let waited = std::time::Instant::now();
            while crate::fault::waiting(point) == 0 {
                if waited.elapsed() > Duration::from_secs(10) {
                    crate::fault::release(before);
                    crate::fault::release(read);
                    panic!("the status never reached {point}");
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        crate::fault::arm(before);
        crate::fault::arm(read);
        std::thread::scope(|scope| {
            let computing = scope.spawn(|| folder.health_status(true).0.unwrap());
            reach(before);
            change();
            crate::fault::release(before);
            reach(read);
            undo();
            crate::fault::release(read);
            computing.join().unwrap()
        })
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_file_changed_and_put_back_while_the_status_read_it_is_not_reused() {
        let (_dir, folder, _server, mut passes) =
            super::super::test_support::watched_notes(&["a.md"]);
        passes.run(&folder, true).unwrap();
        let path = folder.root.join("a.md");
        let original = std::fs::read(&path).unwrap();
        let mut edited = original.clone();
        edited.extend_from_slice(b"\nedited and put back\n");
        let computed = computed_across(
            &folder,
            &path,
            || std::fs::write(&path, &edited).unwrap(),
            || std::fs::write(&path, &original).unwrap(),
        );
        // The witness: the status read the edit.
        assert_eq!(computed.snapshot.pending_uploads, 1, "{computed:?}");

        status_computed();
        let (now, _) = folder.health_status(true);
        assert_eq!(
            status_computed(),
            1,
            "a status read from bytes no longer on the disk was reused"
        );
        assert_eq!(now.unwrap().snapshot.pending_uploads, 0);
        reuses_what_it_would_compute(&folder);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_store_row_changed_and_put_back_while_the_status_read_it_is_not_reused() {
        for own in [false, true] {
            let (_dir, folder, _server, mut passes) =
                super::super::test_support::watched_notes(&["a.md"]);
            passes.run(&folder, true).unwrap();
            let other = store::open(
                &folder
                    .root
                    .join(super::super::STATE_DIR)
                    .join("core.sqlite"),
            )
            .unwrap();
            let hash: String = other
                .query_row(
                    "SELECT content_hash FROM folder_files WHERE path = 'a.md'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            let set = |hash: &str| {
                let sql = "UPDATE folder_files SET content_hash = ?1 WHERE path = 'a.md'";
                if own {
                    folder.core.conn().unwrap().execute(sql, [hash]).unwrap();
                } else {
                    other.execute(sql, [hash]).unwrap();
                }
            };
            let computed = computed_across(
                &folder,
                &folder.root.join("a.md"),
                || set("another"),
                || set(&hash),
            );
            // The witness: the status read the changed row.
            assert_eq!(computed.snapshot.pending_uploads, 1, "{own}: {computed:?}");

            status_computed();
            let (now, _) = folder.health_status(true);
            assert_eq!(
                status_computed(),
                1,
                "{own}: a status read from a row no longer in the store was reused"
            );
            assert_eq!(now.unwrap().snapshot.pending_uploads, 0);
            reuses_what_it_would_compute(&folder);
        }
    }

    fn receipt(sequence: u64, accepted: bool) -> Ack {
        Ack {
            sequence,
            accepted,
            received_at: "2026-01-01T00:00:00.000Z".into(),
        }
    }

    #[test]
    fn pending_reports_survive_restart_and_coalesce_before_retry() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("core.sqlite");
        let conn = store::open(&path).unwrap();
        let mut state = State::default();
        state
            .reserve(
                "opaque",
                Snapshot {
                    pending_uploads: 1,
                    ..Snapshot::default()
                },
                false,
            )
            .unwrap();
        let sent = state.pending.clone().unwrap();
        state
            .reserve(
                "opaque",
                Snapshot {
                    pending_uploads: 3,
                    ..Snapshot::default()
                },
                false,
            )
            .unwrap();
        state.save(&conn).unwrap();
        drop(conn);
        let conn = store::open(&path).unwrap();
        let mut recovered = State::load(&conn).unwrap();
        assert_eq!(
            recovered.pending.as_ref().unwrap().snapshot.pending_uploads,
            3
        );
        recovered.acknowledge(&sent, &receipt(1, true)).unwrap();
        assert_eq!(recovered.pending.as_ref().unwrap().sequence, 2);
        assert_eq!(sent.snapshot.pending_uploads, 1);
        let latest = recovered.pending.clone().unwrap();
        recovered.acknowledge(&latest, &receipt(2, true)).unwrap();
        assert!(recovered.pending.is_none());
    }

    #[test]
    fn a_restored_backup_resequences_the_latest_pending_intent() {
        let mut state = State::default();
        state.reserve("opaque", Snapshot::default(), false).unwrap();
        let sent = state.pending.clone().unwrap();
        state
            .reserve(
                "opaque",
                Snapshot {
                    pending_uploads: 4,
                    ..Snapshot::default()
                },
                false,
            )
            .unwrap();
        let newer = state.pending.clone().unwrap();
        state.acknowledge(&sent, &receipt(50, false)).unwrap();
        assert_eq!(state.pending.as_ref().unwrap().sequence, 2);
        assert_eq!(state.sequence, 50);
        state.acknowledge(&newer, &receipt(50, false)).unwrap();
        assert_eq!(state.pending.as_ref().unwrap().sequence, 2);
        state
            .reserve(
                "opaque",
                Snapshot {
                    pending_uploads: 4,
                    ..Snapshot::default()
                },
                false,
            )
            .unwrap();
        let pending = state.pending.as_ref().unwrap();
        assert_eq!(pending.sequence, 51);
        assert_eq!(pending.snapshot.pending_uploads, 4);
        state.acknowledge(&sent, &receipt(1, true)).unwrap();
        assert_eq!(state.pending.as_ref().unwrap().sequence, 51);
    }

    #[test]
    fn reporting_failure_keeps_content_observations_and_caps_backoff() {
        let mut state = State::default();
        state
            .reserve(
                "opaque",
                Snapshot {
                    pending_uploads: 4,
                    ..Snapshot::default()
                },
                false,
            )
            .unwrap();
        let original = state.pending.clone();
        for _ in 0..20 {
            state.failed(&CoreError::Network("private reason".into()));
        }
        assert_eq!(state.pending, original);
        assert!(state.retry_at <= millis() + 30_000);
        assert!(state.retry_at >= millis() + 29_000);
        state.failed(&CoreError::RateLimited {
            retry_after_seconds: Some(90),
            code: "rate_limited".into(),
            message: "limited".into(),
            details: None,
            request_id: None,
        });
        assert!(state.retry_at >= millis() + 89_000);
    }

    #[test]
    fn aggregates_count_files_and_never_serialize_private_fields() {
        let file = |path: &str, flag, status| FileStatus {
            path: path.into(),
            item_id: Some("secret-item".into()),
            status,
            waits: vec!["edit", "tag", "upload"],
            flag,
            reason: Some("private content and /private/path".into()),
            directory: None,
            warning: Some("private hash".into()),
            over_limit: false,
        };
        let status = StatusReport {
            left: Vec::new(),
            files: vec![
                file("secret.md", None, "waiting"),
                file("restored.md", Some("put_back"), "waiting"),
                file("paused.md", Some("removal"), "held"),
                file("bad.md", Some("unreadable"), "held"),
            ],
            paused: Paused {
                disk: 1,
                pull: 2,
                additions: 0,
                outside_query: 0,
            },
            to_confirm: Vec::new(),
            directories: Vec::new(),
            first_sync: None,
            beneath_waiting: None,
            beneath_waiting_reason: None,
            sync_paused: false,
            unwatched: 0,
            unavailable: false,
            fingerprints_withheld: false,
        };
        let snapshot = local_snapshot(&status);
        assert_eq!(snapshot.pending_uploads, 1);
        assert_eq!(snapshot.paused_removals, 3);
        assert_eq!(
            snapshot.problems,
            vec![Problem {
                code: Code::Unreadable,
                count: 1
            }]
        );
        let body = serde_json::to_string(&snapshot).unwrap();
        for private in ["secret", "private", "hash", "reason", "path", "waits"] {
            assert!(!body.contains(private));
        }
        let pull = PullReport {
            flagged: vec![Flagged {
                path: "secret.md".into(),
                flag: "absent",
                reason: "private".into(),
                item: Some("item".into()),
                over_limit: false,
            }],
            ..PullReport::default()
        };
        assert_eq!(observed_downloads(&pull).0, 1);
    }

    #[test]
    fn a_document_the_scan_holds_for_its_type_is_a_refusal_not_an_upload_waiting() {
        let held = FileStatus {
            path: "unknown.md".into(),
            item_id: None,
            status: "held",
            waits: Vec::new(),
            flag: Some("refused"),
            reason: Some("example.unknown is not a type this copy holds".into()),
            directory: None,
            warning: None,
            over_limit: false,
        };
        let snapshot = local_snapshot(&StatusReport {
            files: vec![held],
            ..StatusReport::default()
        });
        assert_eq!(snapshot.pending_uploads, 0);
        assert_eq!(
            snapshot.problems,
            vec![Problem {
                code: Code::Refused,
                count: 1
            }]
        );
    }

    #[test]
    fn safe_integer_exhaustion_and_invalid_receipts_preserve_pending() {
        let mut state = State {
            sequence: MAX_SAFE,
            ..State::default()
        };
        assert!(state.reserve("opaque", Snapshot::default(), false).is_err());
        let mut state = State::default();
        state.reserve("opaque", Snapshot::default(), false).unwrap();
        let sent = state.pending.clone().unwrap();
        assert!(
            state
                .acknowledge(&sent, &receipt(MAX_SAFE + 1, true))
                .is_err()
        );
        assert_eq!(state.pending, Some(sent));
    }

    fn fixture(server: Option<crate::Server>) -> (tempfile::TempDir, Folder) {
        let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let state_path = dir.path().join(super::super::STATE_DIR);
        std::fs::create_dir(&state_path).unwrap();
        let path = state_path.join("core.sqlite");
        let core = crate::Core::open(&path, server).unwrap();
        {
            let conn = core.conn().unwrap();
            for (key, value) in [
                (store::META_SLICE_TYPES, "[\"core.note\"]"),
                (store::META_SLICE_TIER, "library"),
                (store::META_EVENT_CURSOR, "1"),
                (crate::reach::FENCE, crate::scripted::FENCE),
                (store::META_INSTANCE_ID, crate::scripted::INSTANCE),
            ] {
                store::meta_set(&conn, key, value).unwrap();
            }
            store::upsert_item(
                &conn,
                &store::testing::wire_item(
                    "folder",
                    "system.folder",
                    "active",
                    "2026-01-01T00:00:00Z",
                    serde_json::json!({"query":{"types":["core.note"]}}),
                ),
                None,
                &marfa_rules::catalog::Indexing::default(),
            )
            .unwrap();
        }
        let root_dir = crate::directory::Directory::open(dir.path()).unwrap();
        let state_dir = crate::directory::Directory::open(&state_path).unwrap();
        let store_mark = state_dir
            .entry_identity(std::path::Path::new("core.sqlite"))
            .unwrap();
        let folder = Folder {
            root: dir.path().into(),
            folder: "folder".into(),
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
            root_dir,
            state_dir,
            store_mark,
            unflushed: Default::default(),
            writers: Default::default(),
            writer_wait: Default::default(),
        };
        (dir, folder)
    }

    #[test]
    fn an_offline_clean_copy_does_not_claim_a_full_success() {
        let (_dir, folder) = fixture(None);
        folder.health_observe(false, true, Some(&PullReport::default()), None, false);
        let state = State::load(&folder.core.conn().unwrap()).unwrap();
        assert_eq!(state.last_success_at, None);
        folder.health_observe(true, true, Some(&PullReport::default()), None, false);
        let successful = State::load(&folder.core.conn().unwrap()).unwrap();
        assert!(
            successful.last_success_at.is_some(),
            "a confirmed full pass is the witness"
        );
        folder.heard_failing(&CoreError::Network("private failure".into()));
        folder.health_observe(false, true, None, None, false);
        folder.health_observe(false, false, Some(&PullReport::default()), None, false);
        let later = State::load(&folder.core.conn().unwrap()).unwrap();
        assert_eq!(later.last_success_at, successful.last_success_at);
        assert!(
            later
                .observed
                .unwrap()
                .problems
                .iter()
                .any(|p| p.code == Code::Unavailable)
        );
    }

    fn codes(folder: &Folder) -> Vec<Code> {
        folder
            .observed_health()
            .unwrap()
            .problems
            .iter()
            .map(|p| p.code)
            .collect()
    }

    fn hydrating(folder: &Folder, row_arrived: bool) {
        let conn = folder.core.conn().unwrap();
        store::meta_set(&conn, store::META_HYDRATE_STATE, store::HYDRATE_IN_PROGRESS).unwrap();
        if !row_arrived {
            conn.execute("DELETE FROM items WHERE id = 'folder'", [])
                .unwrap();
        }
    }

    #[test]
    fn a_copy_still_filling_is_no_problem_and_no_success() {
        let (_dir, folder) = fixture(None);
        folder.health_observe(true, true, Some(&PullReport::default()), None, false);
        let succeeded = State::load(&folder.core.conn().unwrap())
            .unwrap()
            .last_success_at;
        assert!(succeeded.is_some());
        folder.heard_failing(&CoreError::Network("down".into()));
        folder.health_observe(false, true, None, None, false);
        assert_eq!(codes(&folder), [Code::Unavailable]);
        folder.health_observe(false, true, None, None, true);
        assert!(codes(&folder).contains(&Code::SettingsInvalid));

        let (_dir, folder) = fixture(None);
        folder.health_observe(true, true, Some(&PullReport::default()), None, false);
        let succeeded = State::load(&folder.core.conn().unwrap())
            .unwrap()
            .last_success_at;
        folder.health_observe(
            false,
            true,
            None,
            Some(&CoreError::HydrationIncomplete),
            false,
        );
        assert_eq!(codes(&folder), []);
        hydrating(&folder, false);
        assert!(matches!(
            folder.status(),
            Err(CoreError::HydrationIncomplete)
        ));
        folder.health_observe(false, true, None, None, false);
        folder.health_observe(
            true,
            true,
            Some(&PullReport::default()),
            Some(&CoreError::HydrationIncomplete),
            false,
        );
        assert_eq!(codes(&folder), []);
        let after = State::load(&folder.core.conn().unwrap()).unwrap();
        assert_eq!(after.last_success_at, succeeded);
        assert_eq!(after.observed.unwrap().last_success_at, succeeded);
    }

    #[test]
    fn a_copy_still_filling_keeps_the_real_problems_it_already_reported() {
        let (_dir, folder) = fixture(None);
        folder.heard_failing(&CoreError::Network("down".into()));
        folder.health_observe(false, true, None, None, false);
        hydrating(&folder, false);
        folder.health_observe(
            false,
            true,
            None,
            Some(&CoreError::HydrationIncomplete),
            false,
        );
        assert_eq!(codes(&folder), [Code::Unavailable]);
    }

    #[test]
    fn settings_that_cannot_be_read_still_report_where_the_copy_is_whole() {
        let (_dir, folder) = fixture(None);
        folder
            .core
            .conn()
            .unwrap()
            .execute("DELETE FROM items WHERE id = 'folder'", [])
            .unwrap();
        assert!(!matches!(
            folder.status(),
            Err(CoreError::HydrationIncomplete)
        ));
        folder.health_observe(false, true, None, None, false);
        assert_eq!(codes(&folder), [Code::SettingsInvalid]);
    }

    #[test]
    fn kept_conflict_bytes_stop_counting_when_the_copy_is_resolved() {
        let (_dir, folder) = fixture(None);
        let note = |id| {
            store::testing::wire_item(
                id,
                "core.note",
                "active",
                "2026-01-01T00:00:00Z",
                serde_json::json!({"title":"Note"}),
            )
        };
        let copy = note("copy");
        {
            let conn = folder.core.conn().unwrap();
            store::upsert_item(
                &conn,
                &note("original"),
                None,
                &marfa_rules::catalog::Indexing::default(),
            )
            .unwrap();
            store::upsert_item(
                &conn,
                &copy,
                None,
                &marfa_rules::catalog::Indexing::default(),
            )
            .unwrap();
            store::add_tags(&conn, "copy", &[crate::CONFLICTED_COPY_TAG.into()]).unwrap();
            let edge = crate::wire::WireEdge {
                id: "derivation".into(),
                from_id: "copy".into(),
                to_id: "original".into(),
                edge_type: crate::CONFLICTED_COPY_EDGE.into(),
                properties: Default::default(),
                version: 1,
                created_at: "2026-01-01T00:00:00Z".into(),
                updated_at: "2026-01-01T00:00:00Z".into(),
            };
            store::upsert_edge(&conn, &edge).unwrap();
            state::bind(
                &conn,
                &state::Bound {
                    path: "note.md".into(),
                    item_id: "original".into(),
                    identity: None,
                    volume: state::Volume::Own,
                    content_hash: "hash".into(),
                    presentation: None,
                    blob: None,
                    written_hash: None,
                    links: Vec::new(),
                    embeds: Vec::new(),
                    lines: Vec::new(),
                    edit_line: None,
                    held: None,
                    writes: Default::default(),
                    bases: Default::default(),
                },
            )
            .unwrap();
        }
        assert_eq!(folder.current_conflicts().unwrap(), 1);
        let pull = PullReport {
            flagged: vec![super::super::Flagged {
                path: "pending.md".into(),
                item: Some("pending".into()),
                flag: "unwritten",
                reason: "private".into(),
                over_limit: false,
            }],
            ..PullReport::default()
        };
        folder.health_observe(false, true, Some(&pull), None, false);
        let moved = _dir.path().with_extension("health-moved");
        std::fs::rename(_dir.path(), &moved).unwrap();
        folder.health_observe(false, true, None, None, false);
        let first = State::load(&folder.core.conn().unwrap())
            .unwrap()
            .observed
            .unwrap();
        for _ in 0..3 {
            folder.health_observe(false, true, None, None, false);
        }
        let repeated = State::load(&folder.core.conn().unwrap())
            .unwrap()
            .observed
            .unwrap();
        assert_eq!(
            repeated, first,
            "repeated failed status must retain components without counting them again"
        );
        assert!(
            first
                .problems
                .iter()
                .any(|problem| problem.code == Code::Conflict && problem.count == 1)
        );
        assert!(
            first
                .problems
                .iter()
                .any(|problem| problem.code == Code::HeldFile && problem.count == 1)
        );
        std::fs::rename(&moved, _dir.path()).unwrap();
        store::remove_tag(
            &folder.core.conn().unwrap(),
            "copy",
            crate::CONFLICTED_COPY_TAG,
        )
        .unwrap();
        store::upsert_item(
            &folder.core.conn().unwrap(),
            &copy,
            None,
            &marfa_rules::catalog::Indexing::default(),
        )
        .unwrap();
        assert!(
            folder.core.get("copy").unwrap().is_some(),
            "the user's saved conflict bytes remain"
        );
        assert_eq!(folder.current_conflicts().unwrap(), 0);
    }

    #[test]
    fn a_reporting_failure_does_not_change_a_sync_result_or_its_content_queue() {
        let (_dir, folder) = fixture(Some(crate::Server {
            url: "http://127.0.0.1:9".into(),
            key: "test".into(),
        }));
        let before = folder.core.queue().unwrap();
        folder.health_observe(
            false,
            true,
            None,
            Some(&CoreError::Network("content failure".into())),
            false,
        );
        let report = State::load(&folder.core.conn().unwrap())
            .unwrap()
            .pending
            .unwrap();
        folder.health_send();
        let after = State::load(&folder.core.conn().unwrap()).unwrap();
        assert_eq!(after.pending, Some(report));
        assert_eq!(folder.core.queue().unwrap(), before);
        assert_eq!(after.failures, 1);
    }

    fn reporting_door(
        delay: Duration,
        status: u16,
    ) -> (crate::Server, std::sync::mpsc::Receiver<String>) {
        reporting_door_sequence(delay, status, 1)
    }

    fn reporting_door_sequence(
        delay: Duration,
        status: u16,
        sequence: u64,
    ) -> (crate::Server, std::sync::mpsc::Receiver<String>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (started, waiting) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut stream, request) = loop {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut request = Vec::new();
                let mut bytes = [0; 4096];
                loop {
                    let read = stream.read(&mut bytes).unwrap();
                    request.extend_from_slice(&bytes[..read]);
                    if read == 0 {
                        break;
                    }
                    let text = String::from_utf8_lossy(&request);
                    if let Some((headers, body)) = text.split_once("\r\n\r\n") {
                        let length = headers
                            .lines()
                            .find_map(|line| {
                                line.to_lowercase()
                                    .strip_prefix("content-length: ")
                                    .and_then(|value| value.parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if body.len() >= length {
                            break;
                        }
                    }
                }
                if !request.starts_with(b"GET / ") {
                    break (stream, request);
                }
                let root = format!(
                    r#"{{"name":"marfa","version":"dev","instance_id":"{}","contract":{},"features":[]}}"#,
                    crate::scripted::INSTANCE,
                    crate::contract::CONTRACT_VERSION
                );
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Marfa-Contract: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{root}",
                    crate::contract::CONTRACT_VERSION,
                    root.len()
                );
            };
            started.send(String::from_utf8(request).unwrap()).unwrap();
            std::thread::sleep(delay);
            let body = if status == 200 {
                &serde_json::to_string(&serde_json::json!({"accepted":true,"sequence":sequence,"received_at":"2026-01-01T00:00:00.000Z"})).unwrap()
            } else {
                r#"{"error":{"code":"unauthorized","message":"refused"}}"#
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status} Result\r\nContent-Type: application/json\r\nX-Marfa-Contract: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                crate::contract::CONTRACT_VERSION,
                body.len()
            );
        });
        (
            crate::Server {
                url,
                key: "test".into(),
            },
            waiting,
        )
    }

    #[test]
    fn a_report_names_its_folder_to_no_other_instance_and_expires_the_copy() {
        for replaced in [false, true] {
            let server = crate::scripted::Scripted::start();
            if replaced {
                server.on(
                    "/",
                    vec![crate::scripted::root(
                        "00000000-0000-7000-8000-0000000000fe",
                    )],
                );
            }
            let (_dir, folder) = fixture(Some(crate::Server {
                url: server.url(),
                key: "k".into(),
            }));
            folder.health_observe(false, true, None, None, false);
            let sent = folder.health_send_inner();
            let reported = server
                .paths()
                .iter()
                .filter(|path| path.ends_with("/status"))
                .count();
            assert_eq!(server.seen("/").len(), 1, "replaced {replaced}");
            if !replaced {
                // The witness: the report goes to the copy's own instance.
                assert_eq!(reported, 1);
                continue;
            }
            match sent {
                Err(CoreError::CopyExpired { reason, .. }) => {
                    assert_eq!(reason, crate::http::INSTANCE_CHANGED);
                }
                other => panic!("a report to another instance ended {other:?}"),
            }
            assert_eq!(reported, 0, "the folder's id reached another instance");
            assert!(crate::reach::expired(&folder.core.conn().unwrap()).unwrap());
        }
    }

    #[test]
    fn slow_reporting_releases_the_store_on_shutdown_without_holding_content() {
        let (server, waiting) = reporting_door(Duration::from_secs(3), 200);
        let (_dir, folder) = fixture(Some(server));
        folder.health_observe(false, true, None, None, false);
        let ended = AtomicBool::new(false);
        let start = std::time::Instant::now();
        std::thread::scope(|scope| {
            let reporter = scope.spawn(|| folder.health_follow(&ended));
            waiting.recv_timeout(Duration::from_secs(1)).unwrap();
            assert!(folder.core.queue().unwrap().is_empty());
            store::meta_set(&folder.core.conn().unwrap(), "content-witness", "committed").unwrap();
            ended.store(true, Ordering::SeqCst);
            reporter.join().unwrap();
        });
        assert!(start.elapsed() < Duration::from_secs(3));
        let state = State::load(&folder.core.conn().unwrap()).unwrap();
        assert!(state.pending.is_some());
        assert_eq!(state.failures, 1);
        assert_eq!(
            store::meta_get(&folder.core.conn().unwrap(), "content-witness")
                .unwrap()
                .as_deref(),
            Some("committed")
        );
    }

    #[test]
    fn the_reporter_ends_as_soon_as_the_watch_wakes_it() {
        use super::super::watch::{Raise, Unpark};
        let (_dir, folder) = fixture(None);
        let started = std::time::Instant::now();
        for _ in 0..5 {
            let ended = AtomicBool::new(false);
            std::thread::scope(|scope| {
                let reporter = scope.spawn(|| folder.health_follow(&ended));
                let _woken = Unpark(reporter.thread());
                let _ending = Raise(&ended);
                std::thread::sleep(Duration::from_millis(50));
            });
        }
        // Each reporter left asleep would take a second.
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn a_report_only_credential_refusal_never_starts_renewal() {
        let (server, waiting) = reporting_door(Duration::ZERO, 401);
        let (_dir, folder) = fixture(Some(server));
        let renewed = std::sync::Arc::new(AtomicBool::new(false));
        let called = std::sync::Arc::clone(&renewed);
        folder.core.renew_credential_with(Box::new(move |_| {
            called.store(true, Ordering::SeqCst);
            Ok("fresh".into())
        }));
        folder.health_observe(false, true, None, None, false);
        folder.health_send();
        waiting.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(!renewed.load(Ordering::SeqCst));
        let state = State::load(&folder.core.conn().unwrap()).unwrap();
        assert!(state.pending.is_some());
        assert!(
            !state
                .observed
                .unwrap()
                .problems
                .iter()
                .any(|problem| problem.code == Code::CredentialRefused)
        );
    }
    #[test]
    fn review_dead_current_write_must_prevent_success() {
        let (dir, folder) = fixture(None);
        let content = "local text\n";
        std::fs::write(dir.path().join("Note.md"), content).unwrap();
        {
            let conn = folder.core.conn().unwrap();
            store::upsert_item(
                &conn,
                &store::testing::wire_item(
                    "note",
                    "core.note",
                    "active",
                    "2026-01-01T00:00:00Z",
                    serde_json::json!({"title":"Note"}),
                ),
                None,
                &marfa_rules::catalog::Indexing::default(),
            )
            .unwrap();
            state::bind(
                &conn,
                &state::Bound {
                    path: "Note.md".into(),
                    item_id: "note".into(),
                    identity: None,
                    volume: state::Volume::Own,
                    content_hash: state::hash(content.as_bytes()),
                    presentation: None,
                    blob: None,
                    written_hash: None,
                    links: vec![],
                    embeds: Vec::new(),
                    lines: vec![],
                    edit_line: None,
                    held: None,
                    writes: Default::default(),
                    bases: Default::default(),
                },
            )
            .unwrap();
            conn.execute("INSERT INTO queue (id,kind,item_id,idempotency_key,payload,sent,queued_at) VALUES ('edit','update_item','note','edit','{}',1,'2026-01-01T00:00:00Z')", []).unwrap();
        }
        folder.health_observe(false, true, Some(&PullReport::default()), None, false);
        let before = State::load(&folder.core.conn().unwrap()).unwrap();
        assert_eq!(
            before.observed.unwrap().pending_uploads,
            1,
            "witness: current file write counts before terminal failure"
        );
        folder
            .core
            .conn()
            .unwrap()
            .execute("UPDATE queue SET verdict='dead' WHERE id='edit'", [])
            .unwrap();
        folder.health_observe(true, true, Some(&PullReport::default()), None, false);
        let after = State::load(&folder.core.conn().unwrap()).unwrap();
        let dead_snapshot = after.observed.unwrap();
        assert_eq!(dead_snapshot.pending_uploads, 1);
        assert!(
            dead_snapshot
                .problems
                .iter()
                .any(|problem| problem.code == Code::HeldFile)
        );
        assert_eq!(
            std::fs::read(dir.path().join("Note.md")).unwrap(),
            content.as_bytes()
        );
        {
            let conn = folder.core.conn().unwrap();
            conn.execute(
                "UPDATE queue SET payload=?1 WHERE id='edit'",
                [r#"{"properties":{"title":"pending","body":"local text"},"properties_mode":"replace"}"#],
            )
            .unwrap();
            conn.execute("INSERT INTO queue (id,kind,item_id,idempotency_key,payload,sent,verdict,queued_at) VALUES ('later','update_item','note','later',?1,1,NULL,'2026-01-01T00:00:01Z')", [r#"{"properties":{"title":"confirmed"}}"#]).unwrap();
        }
        store::record_verdict(
            &folder.core.conn().unwrap(),
            "later",
            &store::Answered {
                verdict: crate::Verdict::Accepted,
                reason: None,
                answer: None,
                conflicted_copy_id: None,
            },
        )
        .unwrap();
        folder.health_observe(true, true, Some(&PullReport::default()), None, false);
        let partial = State::load(&folder.core.conn().unwrap()).unwrap();
        assert_eq!(
            partial.observed.unwrap().pending_uploads,
            1,
            "a newer confirmed title does not establish the dead body landed"
        );
        assert!(partial.last_success_at.is_none());
        {
            let conn = folder.core.conn().unwrap();
            conn.execute("INSERT INTO queue (id,kind,item_id,idempotency_key,payload,sent,verdict,queued_at) VALUES ('body','update_item','note','body',?1,1,NULL,'2026-01-01T00:00:02Z')", [r#"{"properties":{"body":"confirmed"}}"#]).unwrap();
        }
        store::record_verdict(
            &folder.core.conn().unwrap(),
            "body",
            &store::Answered {
                verdict: crate::Verdict::Accepted,
                reason: None,
                answer: None,
                conflicted_copy_id: None,
            },
        )
        .unwrap();
        folder.health_observe(true, true, Some(&PullReport::default()), None, false);
        let recovered = State::load(&folder.core.conn().unwrap()).unwrap();
        assert_eq!(recovered.observed.as_ref().unwrap().pending_uploads, 0);
        assert!(recovered.observed.as_ref().unwrap().problems.is_empty());
        assert!(recovered.last_success_at.is_some());
        assert_eq!(
            folder
                .core
                .queue()
                .unwrap()
                .iter()
                .find(|row| row.id == "edit")
                .unwrap()
                .verdict,
            Some(crate::Verdict::Dead)
        );
        assert!(
            after.last_success_at.is_none(),
            "a current dead write cannot establish success"
        );
    }

    #[test]
    fn review_unreadable_unbound_directory_must_prevent_success() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, folder) = fixture(None);
        let child = dir.path().join("unreadable");
        std::fs::create_dir(&child).unwrap();
        std::fs::write(child.join("Note.md"), "unsynced note\n").unwrap();
        let readable = folder.status().unwrap();
        assert_eq!(
            readable.files.len(),
            1,
            "witness: the unbound file is present when readable"
        );
        folder.health_observe(false, true, None, None, false);
        let _shut = crate::test_folders::locked(&child, 0o000);
        let scan = folder.scan().unwrap();
        assert!(
            scan.directories
                .iter()
                .any(|entry| entry.flag == "unreadable")
        );
        folder.health_observe(true, true, Some(&PullReport::default()), None, false);
        let after = State::load(&folder.core.conn().unwrap()).unwrap();
        for _ in 0..3 {
            folder.health_observe(true, true, Some(&PullReport::default()), None, false);
        }
        assert_eq!(
            State::load(&folder.core.conn().unwrap()).unwrap().observed,
            after.observed
        );
        std::fs::set_permissions(&child, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            after.observed.as_ref().unwrap().pending_uploads,
            1,
            "retain the last observed upload instead of inferring absence"
        );
        assert_eq!(
            after.observed.as_ref().unwrap().problems,
            vec![Problem {
                code: Code::Unreadable,
                count: 1
            }]
        );
        std::fs::remove_file(child.join("Note.md")).unwrap();
        folder.health_observe(true, true, Some(&PullReport::default()), None, false);
        let recovered = State::load(&folder.core.conn().unwrap()).unwrap();
        assert_eq!(recovered.observed.as_ref().unwrap().pending_uploads, 0);
        assert!(recovered.observed.as_ref().unwrap().problems.is_empty());
        assert!(recovered.last_success_at.is_some());
        assert!(
            after.last_success_at.is_none(),
            "an incomplete inventory cannot establish success"
        );
    }
    #[test]
    fn review_coalescing_must_keep_server_sequence_floor() {
        let mut state = State::default();
        state.reserve("opaque", Snapshot::default(), false).unwrap();
        let sent = state.pending.clone().unwrap();
        state.failed(&CoreError::Network("newer retry".into()));
        let failures = (state.failures, state.retry_at);
        for count in 1..=4 {
            state
                .reserve(
                    "opaque",
                    Snapshot {
                        pending_uploads: count,
                        ..Snapshot::default()
                    },
                    false,
                )
                .unwrap();
            let pending = state.pending.clone();
            state.acknowledge(&sent, &receipt(10_000, false)).unwrap();
            assert_eq!(
                state.pending, pending,
                "obsolete receipt must preserve newer content"
            );
            assert_eq!((state.failures, state.retry_at), failures);
            assert_eq!(
                state.sequence,
                10_000.max(pending.unwrap().sequence),
                "obsolete receipt must retain server knowledge"
            );
        }
        assert!(state.pending.as_ref().unwrap().sequence > 10_000);
        assert_eq!(state.pending.as_ref().unwrap().snapshot.pending_uploads, 4);
        state.acknowledge(&sent, &receipt(1, true)).unwrap();
        assert!(state.pending.as_ref().unwrap().sequence > 10_000);
        assert_eq!((state.failures, state.retry_at), failures);
    }
    #[test]
    fn a_persisted_obsolete_floor_sends_a_fresh_snapshot_after_restart() {
        let (server, request) = reporting_door_sequence(Duration::ZERO, 200, 51);
        let (dir, folder) = fixture(Some(server));
        folder.health_observe(false, true, None, None, false);
        let mut state = State::load(&folder.core.conn().unwrap()).unwrap();
        let sent = state.pending.clone().unwrap();
        state
            .reserve(
                &sent.folder_store_id,
                Snapshot {
                    pending_uploads: 9,
                    ..Snapshot::default()
                },
                false,
            )
            .unwrap();
        let newer = state.pending.clone().unwrap();
        state.acknowledge(&sent, &receipt(50, false)).unwrap();
        assert_eq!(state.pending, Some(newer));
        state.save(&folder.core.conn().unwrap()).unwrap();
        std::fs::write(dir.path().join("Fresh.md"), "current bytes\n").unwrap();
        let recovered = State::load(&folder.core.conn().unwrap()).unwrap();
        assert_eq!(recovered.sequence, 50);
        assert_eq!(recovered.pending.unwrap().snapshot.pending_uploads, 9);
        folder.health_send_inner().unwrap();
        let request = request.recv_timeout(Duration::from_secs(1)).unwrap();
        let report: Report =
            serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(report.sequence, 51);
        assert_eq!(
            report.snapshot.pending_uploads, 1,
            "send must observe disk, not reuse either cached report"
        );
        let final_state = State::load(&folder.core.conn().unwrap()).unwrap();
        assert!(final_state.pending.is_none());
        assert_eq!(final_state.observed.unwrap().pending_uploads, 1);
    }

    #[test]
    fn an_equal_rejection_resnapshots_and_an_exhausted_floor_keeps_pending() {
        let (dir, folder) = fixture(None);
        folder.health_observe(false, true, None, None, false);
        let mut state = State::load(&folder.core.conn().unwrap()).unwrap();
        let sent = state.pending.clone().unwrap();
        state
            .acknowledge(&sent, &receipt(sent.sequence, false))
            .unwrap();
        assert_eq!(state.pending, Some(sent.clone()));
        state.save(&folder.core.conn().unwrap()).unwrap();
        std::fs::write(dir.path().join("Fresh.md"), "current bytes\n").unwrap();
        folder.health_refresh_for_receipt(sent.sequence).unwrap();
        let mut state = State::load(&folder.core.conn().unwrap()).unwrap();
        let latest = state.pending.clone().unwrap();
        assert_eq!(latest.sequence, sent.sequence + 1);
        assert_eq!(latest.snapshot.pending_uploads, 1);
        state.acknowledge(&sent, &receipt(MAX_SAFE, false)).unwrap();
        assert_eq!(state.pending, Some(latest.clone()));
        assert!(
            state
                .reserve(&latest.folder_store_id, latest.snapshot, true)
                .is_err()
        );
        assert_eq!(state.sequence, MAX_SAFE);
        assert!(state.pending.is_some());
    }

    #[test]
    fn a_removed_copy_asks_its_own_server_to_drop_its_report_and_says_what_it_holds() {
        use crate::scripted::{Scripted, json, refusal};
        for (answer, another_instance, expected) in [
            (
                Some(json(200, r#"{"ok":true,"remaining":0}"#)),
                false,
                "withdrawn",
            ),
            (
                Some(json(200, r#"{"ok":true,"remaining":1}"#)),
                false,
                "kept",
            ),
            (Some(refusal(404, FOLDER_COPY_NOT_FOUND)), false, "none"),
            (Some(refusal(404, "item_not_found")), false, "kept"),
            (Some(refusal(503, "write_contention")), false, "kept"),
            (None, true, "kept"),
        ] {
            let server = Scripted::start();
            let (_dir, folder) = fixture(Some(crate::Server {
                url: server.url(),
                key: "k".into(),
            }));
            // The witness: a copy that never took a store id has nothing to withdraw, and asks nothing.
            assert_eq!(folder.withdraw_report(false), CopyReport::NoneHeld);
            assert!(server.paths().iter().all(|path| !path.contains("/status")));
            let copy = elsewhere::store_id(&folder.core).unwrap();
            let path = format!("/folders/folder/status/{copy}");
            if let Some(answer) = answer {
                server.on(&path, vec![answer]);
            }
            let report = folder.withdraw_report(another_instance);
            let asked = server.seen(&path);
            match expected {
                "withdrawn" => assert_eq!(report, CopyReport::Withdrawn { copy: copy.clone() }),
                "none" => assert_eq!(report, CopyReport::NoneHeld),
                _ => {
                    assert_eq!(report.copy(), Some(copy.as_str()), "{expected}");
                    assert!(
                        report
                            .kept_because()
                            .is_some_and(|reason| !reason.is_empty())
                    );
                }
            }
            if another_instance {
                assert!(
                    asked.is_empty(),
                    "another instance was asked about this copy"
                );
                continue;
            }
            assert_eq!(asked.len(), 1);
            assert_eq!(asked[0].method, "DELETE");
            assert_eq!(
                asked[0].instance.as_deref(),
                Some(crate::scripted::INSTANCE)
            );
        }
    }

    #[test]
    fn a_removed_copy_renews_a_refused_token_to_drop_its_report() {
        use crate::scripted::{Scripted, json, refusal};
        let server = Scripted::start();
        let (_dir, folder) = fixture(Some(crate::Server {
            url: server.url(),
            key: "stale".into(),
        }));
        folder
            .core
            .renew_credential_with(Box::new(|_| Ok("fresh".into())));
        let copy = elsewhere::store_id(&folder.core).unwrap();
        let path = format!("/folders/folder/status/{copy}");
        server.on(
            &path,
            vec![
                refusal(401, "unauthorized"),
                json(200, r#"{"ok":true,"remaining":0}"#),
            ],
        );
        assert_eq!(
            folder.withdraw_report(false),
            CopyReport::Withdrawn { copy: copy.clone() }
        );
        let sent: Vec<_> = server
            .seen(&path)
            .into_iter()
            .map(|seen| seen.authorization)
            .collect();
        assert_eq!(
            sent,
            [Some("Bearer stale".into()), Some("Bearer fresh".into())]
        );
    }
}
