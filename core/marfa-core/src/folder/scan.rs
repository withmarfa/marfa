use std::cell::RefCell;
use std::collections::BTreeSet;
use std::sync::atomic::Ordering;

use crate::Seen;

use super::basing;
use super::beneath::PendingBeneath;
use super::default_edges::default_edges_of;
use super::detached::{self, Places, Unread, Volumes};
use super::elsewhere::Taken;
use super::embeds::{OnDisk, Target};
use super::push::{admission_hold, file_item_draft, new_document};
use super::scoped::{Guard, Inventory, Looked, Plan, Reading, linked_elsewhere};
use super::settings::OutsideQuery;
use super::{
    Among, BTreeMap, BoundFiles, Captured, Carriers, Catalog, ControlFlow, CoreError, Duration,
    EdgeTypes, EdgeWork, Flagged, Folder, HashMap, HashSet, Hold, ID_FIELD, Item, ItemState,
    KEPT_LOOK, Lists, Look, Lost, Names, OnceCell, Path, PathBuf, Peers, RENAME_GRACE, Resolver,
    Result, ScanReport, Scanned, Settings, Unsure, Value, Waiting, Walked, bytes_of, bytes_type,
    captured_identities, carries_frontmatter, copy_refused, document, embeds, executable, fields,
    held_by_removal, held_until_reread, id_named, identity, is_document, landing, line_of, lines,
    local_admission_refusal, named_by_its_file, near_limit, one_per_name, placement, removal_holds,
    shown, stat_metadata, state, suited, swap_root, text_of, typed_title,
};

/// The files a removal's hold keeps waiting in one scan.
#[derive(Default)]
struct RemovalWaits(Vec<String>);

impl RemovalWaits {
    /// The answer, or `None` where a hold refused it and the file now waits.
    fn of<T>(&mut self, done: Result<T>, path: &str, report: &mut ScanReport) -> Result<Option<T>> {
        match done {
            Ok(done) => Ok(Some(done)),
            Err(error) if removal_holds(&error) => {
                self.wait(path, error.to_string(), report);
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    fn wait(&mut self, path: &str, reason: String, report: &mut ScanReport) {
        report.flagged.push(Flagged {
            path: path.to_string(),
            flag: "waiting",
            reason,
            item: None,
            over_limit: false,
        });
        self.0.push(path.to_string());
    }
}

pub(super) fn kept_text(path: &Path, bytes: &[u8]) -> (String, Option<&'static str>) {
    if !is_document(path) {
        return (String::new(), None);
    }
    match text_of(bytes) {
        Ok(text) => (text.to_string(), None),
        Err(reason) => (String::new(), Some(reason)),
    }
}

#[derive(Debug, Clone)]
struct Claim {
    item_id: String,
    bound: Option<state::Bound>,
    // The path a carried item leaves as its file takes a name the folder sends. `bound` then has the path of the file that carried it, so no step binds the item at a path another item's file can hold.
    left: Option<String>,
}

impl Claim {
    fn of(item_id: &str, bound: Option<state::Bound>) -> Claim {
        Claim {
            item_id: item_id.to_string(),
            bound,
            left: None,
        }
    }

    fn leaving(&self) -> Option<state::Bound> {
        let bound = self.bound.clone()?;
        Some(match &self.left {
            Some(left) => state::Bound {
                path: left.clone(),
                ..bound
            },
            None => bound,
        })
    }
}

// A binding whose file may stand under another name while another file stands at its path, and that cannot be moved to a record this pass.
struct Undecided {
    item_id: String,
    reason: String,
    carried: bool,
}

enum Arrival {
    Here,
    Copy,
    Waits(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Files {
    Write,
    Keep,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Journal {
    Sweep,
    Hold,
}

struct ScanStart {
    report: ScanReport,
    doubt: Option<String>,
    settings: Settings,
    guard: Guard,
    catalog: Catalog,
    edge_types: EdgeTypes,
    lists: Lists,
}

/// folder-documents/embed-rederived
pub(super) const EMBEDS_REREAD: &str = "folder_embeds_references";
// The rule the records follow: `2` keeps the embeds that await their file.
const EMBEDS_RULE: &str = "2";

struct ScanState {
    /// When the pass began, before it captured any file's size and time.
    began: std::time::SystemTime,
    full: bool,
    journal: Journal,
    guard: Guard,
    scope: Option<Scoping>,
    skipped_keys: Vec<String>,
    walk_again: bool,
    reread_embeds: bool,
    settle: Option<Duration>,
    mode: Files,
    report: ScanReport,
    doubt: Option<String>,
    settings: Settings,
    catalog: Catalog,
    edge_types: EdgeTypes,
    lists: Lists,
    walked: Walked,
    incomplete: bool,
    snapshot: Vec<state::Bound>,
    /// Every file the walk found, pushed or not: leaving one out journals it missing and deletes its item.
    seen: HashSet<String>,
    paths: Vec<PathBuf>,
    keys: Vec<String>,
    unanswered: HashSet<String>,
    /// Taken before each read, so a change made during the read differs from what is recorded.
    stats: Vec<(String, String)>,
    unchanged: HashSet<String>,
    early: HashMap<PathBuf, Vec<u8>>,
    shown: HashMap<String, Vec<OnDisk>>,
    embedded: HashSet<String>,
    only_embedded: HashSet<String>,
    files: Vec<Scanned>,
    stale: HashMap<String, String>,
    records: Vec<state::Carried>,
    // Carried items whose file this pass found.
    found: HashSet<String>,
    // Carried items whose file a complete walk did not find.
    gone: HashSet<String>,
    // By directory whose files cannot be read, one of them.
    unread: Unread,
    // Missing files, with their items, that wait for a volume.
    waits: HashSet<(String, String)>,
    removing: super::pull::Removing<String>,
}

struct Scoping {
    inventory: Inventory,
    vanished: Vec<String>,
}

fn unheld_waits(answer: Result<bool>) -> Option<String> {
    match answer {
        Ok(_) | Err(CoreError::NotFound { .. } | CoreError::Forbidden { .. }) => None,
        Err(error) => Some(format!(
            "it carries the id of an item this copy does not hold, which cannot be read yet ({error}); it is taken at the next push"
        )),
    }
}

fn bound_by_path(snapshot: &[state::Bound]) -> HashMap<&str, &state::Bound> {
    snapshot
        .iter()
        .map(|bound| (bound.path.as_str(), bound))
        .collect()
}

// The documents whose records await an embed that names a file which `came`: folder-documents/embed-file-arrives.
fn awaiting<'b>(
    snapshot: &'b [state::Bound],
    index: &embeds::Files,
    came: impl Fn(&str) -> bool,
) -> HashSet<&'b str> {
    snapshot
        .iter()
        .filter(|bound| {
            bound.writes.awaited.iter().any(|embed| {
                index
                    .answering(&bound.path, embed)
                    .is_some_and(|at| came(&at))
            })
        })
        .map(|bound| bound.path.as_str())
        .collect()
}

fn embedded_by(
    files: &[Scanned],
    claims: &[Option<Claim>],
    shown: &HashMap<String, Vec<OnDisk>>,
) -> HashMap<String, HashSet<String>> {
    let mut by_path: HashMap<String, HashSet<String>> = HashMap::new();
    for (host, claim) in files.iter().zip(claims) {
        let (Some(found), Some(claim)) = (shown.get(&host.key), claim) else {
            continue;
        };
        for embed in found {
            if let Target::At(at) = &embed.target {
                by_path
                    .entry(marfa_rules::names::folded(at))
                    .or_default()
                    .insert(claim.item_id.clone());
            }
        }
    }
    by_path
}

pub(super) enum Missing {
    Moved,
    Arriving,
    Unsure(String),
    Changed(&'static str),
    Deleted,
    Gone,
    Carried,
    BoundAt(String),
    // Only a walk can tell that no file of the item is in the folder.
    Unwalked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Letting {
    Sweep,
    // Read only the files events named, so lets no item go.
    Quick,
    // A removal waits for the person, so only a file whose item is in the bin or gone already is let go.
    Waiting,
    Confirmed,
    Trash,
}

enum Carry {
    Moved,
    // Another file of the item stands at another path it is bound at.
    Elsewhere,
    // A write or a removal at one of its paths is not settled, or one of its paths cannot be reached.
    Unsettled,
}

fn unsettled_path(carrier: &str) -> String {
    format!(
        "Marfa has not finished with the item whose file was here, which {carrier} carries now, so this file waits for a scan that can move that item"
    )
}

fn is_read(files: &[Scanned], item_id: &str, identity: Option<&str>) -> bool {
    files.iter().any(|file| {
        file.id.as_deref() == Some(item_id)
            || identity.is_some() && file.mark.as_deref() == identity
    })
}

const DECIDE_ATTEMPTS: usize = 3;

#[derive(Default)]
pub(super) struct Sweep {
    members: OnceCell<HashSet<String>>,
    shown: OnceCell<(EdgeTypes, Names)>,
    /// Decided before the sweep queues any delete, since a queued delete takes its item out of the names and links other files render, so a file decided on afterwards would read as changed.
    decided: RefCell<HashMap<String, (Seen, bool)>>,
}

impl Sweep {
    fn shown(&self, folder: &Folder, catalog: &Catalog) -> Result<&(EdgeTypes, Names)> {
        if let Some(shown) = self.shown.get() {
            return Ok(shown);
        }
        let conn = folder.core.conn()?;
        let loaded = (
            EdgeTypes::load(&conn)?,
            Names::load(&conn, catalog, &BoundFiles)?,
        );
        Ok(self.shown.get_or_init(|| loaded))
    }
}

/// A time this cannot read has not passed, since a delete cannot be taken back.
pub(super) fn elapsed_past(since: &str, now_ms: i64, grace: Duration) -> bool {
    millis_of(since).is_some_and(|since| now_ms.saturating_sub(since) >= grace.as_millis() as i64)
}

fn millis_of(stamp: &str) -> Option<i64> {
    marfa_rules::time::read(stamp).ok()
}

impl Folder {
    pub(super) fn grace_running(&self, at: std::time::SystemTime) -> Result<bool> {
        let now = crate::store::millis_at(at);
        let grace = RENAME_GRACE.as_millis() as i64;
        Ok(state::journaled(&*self.core.conn()?)?.iter().any(|row| {
            millis_of(&row.missing_since).is_some_and(|since| now.saturating_sub(since) < grace)
        }))
    }

    pub fn scan(&self) -> Result<ScanReport> {
        self.refuse_while_stopped()?;
        self.scan_as(true, None, Files::Write, Reading::Walk, Journal::Sweep)
    }

    pub(super) fn scan_holding_missing(&self) -> Result<ScanReport> {
        self.scan_as(false, None, Files::Write, Reading::Walk, Journal::Hold)
    }

    // Binds each file where it moved to. Writes no file, and lets no item of a missing one go.
    pub(super) fn scan_for_moves(&self) -> Result<ScanReport> {
        self.scan_as(false, None, Files::Keep, Reading::Walk, Journal::Hold)
    }

    pub(super) fn scan_keeping_files(&self) -> Result<ScanReport> {
        self.scan_as(true, None, Files::Keep, Reading::Walk, Journal::Sweep)
    }

    pub fn scan_watching(&self, full: bool, settle: Duration) -> Result<ScanReport> {
        self.scan_watching_within(full, settle, Reading::Walk)
    }

    pub(super) fn scan_watching_within(
        &self,
        full: bool,
        settle: Duration,
        reading: Reading<'_>,
    ) -> Result<ScanReport> {
        self.scan_as(full, Some(settle), Files::Write, reading, Journal::Sweep)
    }

    fn scan_as(
        &self,
        full: bool,
        settle: Option<Duration>,
        mode: Files,
        reading: Reading<'_>,
        journal: Journal,
    ) -> Result<ScanReport> {
        self.refuse_while_unread()?;
        let _log = self.core.long_log()?;
        self.read_limit_if_holding();
        let start = match self.scan_root(mode)? {
            ControlFlow::Break(report) => return Ok(report),
            ControlFlow::Continue(start) => start,
        };
        self.seed_unseeded()?;
        self.settle_answers()?;
        if mode == Files::Write {
            // Before the files are read, so a held-back state is not read as the file's change.
            self.settle_held_states()?;
        }
        self.look_at_copies(mode == Files::Write)?;
        // On a full pass alone: one file that cannot be read keeps the read from ending, and each quick pass would then read every file.
        let reread_embeds = full
            && crate::store::meta_get(&*self.core.conn()?, EMBEDS_REREAD)?.as_deref()
                != Some(EMBEDS_RULE);
        let watching = !full && mode == Files::Write && settle.is_some();
        let plan = match reading {
            Reading::Named(scope) if watching => {
                self.plan_scoped(&start.settings, &start.lists, scope)?
            }
            _ => {
                self.forget_inventory();
                None
            }
        };
        let keep = watching && !matches!(reading, Reading::Walk);
        let mut scan = match self.walk_for_scan(start, full, settle, mode, plan)? {
            ControlFlow::Break(report) => return Ok(report),
            ControlFlow::Continue(scan) => scan,
        };
        scan.reread_embeds = reread_embeds;
        scan.journal = journal;
        if self.read_unchanged_and_documents(&mut scan)?.is_break() {
            // Nothing has been written yet, so a walk can take over.
            let again = if keep {
                Reading::Keeping
            } else {
                Reading::Walk
            };
            return self.scan_as(full, settle, mode, again, journal);
        }
        self.count_unchanged(&mut scan);
        self.read_rest(&mut scan)?;
        if self.root_left(&mut scan).is_break() {
            return Ok(scan.report);
        }
        scan.stale =
            self.fold_stale_saves(&mut scan.files, &scan.snapshot, &mut scan.seen, scan.mode)?;
        self.refresh_catalog(&mut scan)?;
        let peers = Peers::of(self, scan.doubt.take());
        let (mut claims, mut waiting, mut replaced) = self.claim_scanned(&mut scan, &peers)?;
        if scan.scope.is_some() && Self::walks_first(&scan, &claims, &waiting, &replaced) {
            // Nothing has been queued yet, so a walk can take over.
            self.forget_inventory();
            return self.scan_as(full, settle, mode, Reading::Keeping, journal);
        }
        self.follow_embeds_of_documents(&mut scan, &claims)?;
        // Before any item is given a file beside or any file is bound, either of which would end the binding a carried item is recorded from.
        self.carry_left_out(&mut scan, &mut claims, &mut waiting, &mut replaced)?;
        self.give_replaced_beside(&scan, &replaced)?;
        self.keep_displaced(&scan.files, &claims)?;
        #[cfg(debug_assertions)]
        crate::fault::gate("gate-folder-scan-read");
        let taking = self.core.taking_many();
        let work = match self.queue_scanned(&mut scan, claims, waiting)? {
            ControlFlow::Break(()) => return Ok(scan.report),
            ControlFlow::Continue(work) => work,
        };
        drop(taking);
        #[cfg(debug_assertions)]
        if crate::fault::fails(|| "folder-scan-edges") {
            return Err(CoreError::Store("folder-scan-edges".into()));
        }
        self.queue_edge_work(&mut scan, work)?;
        self.give_judged_beside()?;
        self.send_forms(
            &scan.files,
            &scan.snapshot,
            &scan.catalog,
            &scan.edge_types,
            &self.withheld()?,
        )?;
        self.settle_default_edges(&scan.settings)?;
        self.settle_held_states()?;
        if scan.reread_embeds && !scan.incomplete {
            crate::store::meta_set(&*self.core.conn()?, EMBEDS_REREAD, EMBEDS_RULE)?;
        }
        self.record_stats(&scan)?;
        self.note_limit_holds(&scan.report, full)?;
        if self.root_left(&mut scan).is_break() {
            return Ok(scan.report);
        }
        if self.sweep(&mut scan, &peers)?.is_break() {
            return Ok(scan.report);
        }
        if scan.walk_again {
            self.forget_inventory();
            let mut walked = self.scan_as(full, settle, mode, Reading::Keeping, journal)?;
            walked.absorb_quick(scan.report);
            return Ok(walked);
        }
        scan.report.root_gone = scan.report.root_gone.or_else(|| self.root_gone());
        if keep && !scan.incomplete && scan.report.root_gone.is_none() {
            self.leave_inventory(&mut scan);
        }
        Ok(scan.report)
    }

    fn leave_inventory(&self, scan: &mut ScanState) {
        if scan.walked.crossed {
            self.forget_inventory();
            return;
        }
        if !scan.stale.is_empty()
            || scan.files.iter().any(|file| file.folded)
            || scan.seen.len() != scan.keys.len() && scan.scope.is_none()
            || scan.keys.iter().any(|key| !scan.seen.contains(key))
            || scan
                .walked
                .opened
                .values()
                .any(|captured| linked_elsewhere(&captured.metadata.borrow()))
        {
            return;
        }
        let skipped: HashSet<&str> = scan.skipped_keys.iter().map(String::as_str).collect();
        let settled = |key: &String| scan.unchanged.contains(key) || skipped.contains(key.as_str());
        let inventory = match scan.scope.take() {
            Some(Scoping {
                mut inventory,
                vanished,
            }) => {
                for key in vanished.iter().chain(&scan.keys) {
                    inventory.dirty.remove(key);
                    inventory.skipped.remove(key);
                }
                for key in &scan.keys {
                    if skipped.contains(key.as_str()) {
                        inventory.skipped.insert(key.clone());
                    } else if !settled(key) {
                        inventory.dirty.insert(key.clone());
                    }
                }
                inventory.keys = std::mem::take(&mut scan.seen);
                inventory
            }
            None => Inventory {
                guard: scan.guard.clone(),
                dirty: scan
                    .keys
                    .iter()
                    .filter(|key| !settled(key))
                    .cloned()
                    .collect(),
                skipped: scan.skipped_keys.iter().cloned().collect(),
                index: embeds::Files::of(&scan.keys),
                keys: std::mem::take(&mut scan.seen),
                directories: scan.walked.directories.clone(),
                unread: std::mem::take(&mut scan.unread),
                secrets: scan.walked.secrets.clone(),
            },
        };
        self.keep_inventory(inventory);
    }

    fn read_limit_if_holding(&self) {
        let holding = self
            .core
            .conn()
            .is_ok_and(|conn| matches!(crate::store::limit_marked(&conn), Ok(true)));
        if holding && let Ok(http) = self.core.http() {
            let _ = crate::catch_up::refuse_another_instance(&self.core, http);
        }
    }

    fn note_limit_holds(&self, report: &ScanReport, full: bool) -> Result<()> {
        let held = report.flagged.iter().any(|flagged| flagged.over_limit);
        if held || full {
            crate::store::note_limit_held(&*self.core.conn()?, held)?;
        }
        Ok(())
    }

    fn scan_root(&self, mode: Files) -> Result<ControlFlow<ScanReport, ScanStart>> {
        if let Some(gone) = self.root_gone() {
            return Ok(ControlFlow::Break(ScanReport {
                root_gone: Some(gone),
                ..ScanReport::default()
            }));
        }
        if mode == Files::Write {
            self.settle_displaced()?;
            self.settle_retained()?;
        }
        self.settle_landings()?;
        let (registry, lost) = self.register();
        let doubt = registry.clone().filter(|_| lost);
        let report = ScanReport {
            registry,
            ..ScanReport::default()
        };
        let settings = self.settings()?;
        let (catalog, edge_types) = {
            let conn = self.core.conn()?;
            (crate::catalog::load(&conn)?, EdgeTypes::load(&conn)?)
        };
        let lists = settings.lists()?;
        let guard = self.guard_of(&settings)?;
        Ok(ControlFlow::Continue(ScanStart {
            report,
            doubt,
            settings,
            guard,
            catalog,
            edge_types,
            lists,
        }))
    }

    fn walk_for_scan(
        &self,
        start: ScanStart,
        full: bool,
        settle: Option<Duration>,
        mode: Files,
        plan: Option<Plan>,
    ) -> Result<ControlFlow<ScanReport, ScanState>> {
        let ScanStart {
            mut report,
            doubt,
            settings,
            guard,
            catalog,
            edge_types,
            lists,
        } = start;
        if crate::fault::named("replace-root-before-scan-walk").is_some() {
            std::fs::rename(&self.root, self.root.with_extension("original"))
                .expect("move original root for fault");
            std::fs::rename(self.root.with_extension("replacement"), &self.root)
                .expect("install replacement root for fault");
        }
        let began = plan
            .as_ref()
            .map_or_else(std::time::SystemTime::now, |plan| plan.began);
        let (walked, scoped) = match plan {
            Some(plan) => {
                let Plan {
                    inventory,
                    found,
                    opened,
                    vanished,
                    snapshot,
                    ..
                } = plan;
                let walked = Walked {
                    files: found.iter().map(|(path, _)| path.clone()).collect(),
                    opened,
                    directories: inventory.directories.clone(),
                    secrets: inventory.secrets.clone(),
                    ..Walked::default()
                };
                let keys = found.into_iter().map(|(_, key)| key).collect();
                (walked, Some((inventory, vanished, keys, snapshot)))
            }
            None => {
                let mut walked = self.walked(&lists);
                if mode == Files::Write && self.settle_found(&walked.kept)? {
                    self.settle_retained()?;
                    walked = self.walked(&lists);
                }
                (walked, None)
            }
        };
        let incomplete = walked.incomplete();
        if full && walked.kept_everywhere {
            self.clear_unfound(&walked.kept)?;
            self.forget_unwalked(&walked.kept)?;
        }
        self.settle_landings()?;
        swap_root(&self.root, "replace-root-before-capture");
        if let Some(gone) = self.root_gone() {
            report.root_gone = Some(gone);
            return Ok(ControlFlow::Break(report));
        }
        let state_left = self
            .state_dir
            .entries()
            .unwrap_or_default()
            .into_iter()
            .map(PathBuf::from)
            .filter(|name| landing::left_behind(name));
        if mode == Files::Write {
            for (route, left) in &walked.left {
                if let Ok(directory) = route.open() {
                    let _ = directory.unlink(left);
                }
            }
        }
        for left in state_left {
            let _ = self.state_dir.unlink(&left);
        }
        // Before the files are read, so nothing the scan sends was read before a stopped removal settled.
        let removing = self.settle_taken(|| walked.met().filter(|_| scoped.is_none()))?;
        report.flagged.extend(self.kept_report(&walked.kept)?);
        report.directories = walked.directories.clone();
        report.secrets = walked.secrets.clone();
        let unanswered = crate::store::items_awaiting_their_write(&*self.core.conn()?)?;
        let unread = match &scoped {
            Some(_) => Unread::new(),
            None => self.settle_away()?,
        };
        let (mut snapshot, seen, paths, keys, scope) = match scoped {
            Some((mut inventory, vanished, keys, snapshot)) => {
                let seen = std::mem::take(&mut inventory.keys);
                let paths = walked.files.clone();
                (
                    snapshot,
                    seen,
                    paths,
                    keys,
                    Some(Scoping {
                        inventory,
                        vanished,
                    }),
                )
            }
            None => {
                let snapshot = state::every_bound(&*self.core.conn()?)?;
                let found = walked
                    .files
                    .iter()
                    .map(|path| identity::relative(&self.root, path))
                    .collect::<Result<Vec<String>>>()?;
                let seen: HashSet<String> = found.iter().cloned().collect();
                let (paths, keys) = one_per_name(&walked.files, found, &snapshot, &mut report);
                (snapshot, seen, paths, keys, None)
            }
        };
        let records = state::every_carried(&*self.core.conn()?)?;
        for (at, key) in self.respelled(&snapshot, &seen, &keys, &walked)? {
            if removing.get(&snapshot[at].path).is_none() {
                snapshot[at] = state::respell(&*self.core.conn()?, &snapshot[at], key)?;
            }
        }
        Ok(ControlFlow::Continue(ScanState {
            began,
            full,
            journal: Journal::Sweep,
            guard,
            scope,
            skipped_keys: Vec::new(),
            walk_again: false,
            reread_embeds: false,
            settle,
            mode,
            report,
            doubt,
            settings,
            catalog,
            edge_types,
            lists,
            walked,
            incomplete,
            snapshot,
            seen,
            paths,
            keys,
            unanswered,
            stats: Vec::new(),
            unchanged: HashSet::new(),
            early: HashMap::new(),
            shown: HashMap::new(),
            embedded: HashSet::new(),
            only_embedded: HashSet::new(),
            files: Vec::new(),
            stale: HashMap::new(),
            records,
            found: HashSet::new(),
            gone: HashSet::new(),
            unread,
            waits: HashSet::new(),
            removing,
        }))
    }

    fn read_unchanged_and_documents(&self, scan: &mut ScanState) -> Result<ControlFlow<()>> {
        let full = scan.full;
        let by_path = bound_by_path(&scan.snapshot);
        let by_item: HashMap<&str, &str> = if scan.scope.is_some() {
            scan.snapshot
                .iter()
                .map(|bound| (bound.item_id.as_str(), bound.path.as_str()))
                .collect()
        } else {
            HashMap::new()
        };
        let ScanState {
            paths,
            keys,
            walked,
            unchanged,
            stats,
            early,
            shown,
            embedded,
            scope,
            seen,
            lists,
            incomplete,
            ..
        } = scan;
        if !full {
            // Resolved over every file, so a hard link shares no mark.
            let marks = captured_identities(paths, walked);
            let conn = self.core.conn()?;
            for (path, key) in paths.iter().zip(keys.iter()) {
                if let Some(bound) = by_path.get(key.as_str())
                    && bound.held.is_none()
                    && !bound.holds_refusal()
                    && !bound.untaken()
                    && bound.identity.is_some()
                    && marks.get(path).map(|found| found.key()) == bound.identity
                    && let Some(stat) = walked
                        .opened
                        .get(path)
                        .and_then(|captured| stat_metadata(&captured.metadata.borrow()))
                    && state::stat_of(&conn, key)?.as_deref() == Some(stat.as_str())
                    && crate::store::held_version(&conn, &bound.item_id)?.is_some()
                {
                    unchanged.insert(key.clone());
                }
            }
        }
        // Markdown files first, so a file only an embed names is sent too.
        let walking_index;
        let index: &embeds::Files = match &*scope {
            Some(scoping) => &scoping.inventory.index,
            None => {
                walking_index = embeds::Files::of(keys);
                &walking_index
            }
        };
        let mut in_scope: HashSet<String> = if scope.is_some() {
            keys.iter().cloned().collect()
        } else {
            HashSet::new()
        };
        let hosts = if full {
            HashSet::new()
        } else {
            awaiting(&scan.snapshot, index, |at| {
                by_path.contains_key(at)
                    || keys
                        .iter()
                        .position(|key| key == at)
                        .and_then(|found| walked.opened.get(&paths[found]))
                        .is_some_and(|captured| captured.metadata.borrow().len() > 0)
            })
        };
        let mut reading: Vec<usize> = (0..paths.len()).collect();
        loop {
            let mut named: HashSet<String> = HashSet::new();
            let mut targets: HashSet<String> = HashSet::new();
            for at in reading {
                let (path, key) = (&paths[at], &keys[at]);
                if !carries_frontmatter(path) || unchanged.contains(key) {
                    continue;
                }
                let Ok(bytes) = walked
                    .opened
                    .get(path)
                    .ok_or_else(|| std::io::Error::other("file not opened"))
                    .and_then(Captured::read)
                else {
                    *incomplete = true;
                    continue;
                };
                if let Some(stat) = walked
                    .opened
                    .get(path)
                    .and_then(|captured| stat_metadata(&captured.metadata.borrow()))
                {
                    stats.push((key.clone(), stat));
                }
                let Ok(text) = text_of(&bytes) else {
                    named.extend(document::id_line_of(&bytes));
                    early.insert(path.clone(), bytes);
                    continue;
                };
                let read = document::read(text);
                named.extend(
                    read.front
                        .get(ID_FIELD)
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .or_else(|| document::id_line(text)),
                );
                let mut found = Vec::new();
                for embed in marfa_rules::body::embeds(&read.body) {
                    if let Some(embed) = embeds::on_disk(key, &embed, index) {
                        if let Target::At(at) = &embed.target {
                            embedded.insert(at.clone());
                            targets.insert(at.clone());
                        }
                        found.push(embed);
                    }
                }
                if !found.is_empty() {
                    shown.insert(key.clone(), found);
                }
                early.insert(path.clone(), bytes);
            }
            let mut next: Vec<usize> = (0..paths.len())
                .filter(|at| {
                    unchanged.contains(&keys[*at])
                        && by_path.get(keys[*at].as_str()).is_some_and(|bound| {
                            named.contains(&bound.item_id) || hosts.contains(bound.path.as_str())
                        })
                })
                .collect();
            for at in &next {
                unchanged.remove(&keys[*at]);
            }
            if let Some(scoping) = scope.as_ref() {
                let outside = named
                    .iter()
                    .filter_map(|id| by_item.get(id.as_str()).copied())
                    .chain(
                        targets
                            .iter()
                            .map(String::as_str)
                            .filter(|key| scoping.inventory.skipped.contains(*key)),
                    )
                    .chain(hosts.iter().copied())
                    .filter(|key| seen.contains(*key) && !in_scope.contains(*key))
                    .map(str::to_string)
                    .collect::<std::collections::BTreeSet<String>>();
                for key in outside {
                    let Some(Looked::File(path, captured)) =
                        self.look_at(lists, &scoping.inventory, &key)
                    else {
                        return Ok(ControlFlow::Break(()));
                    };
                    next.push(paths.len());
                    walked.opened.insert(path.clone(), *captured);
                    walked.files.push(path.clone());
                    paths.push(path);
                    in_scope.insert(key.clone());
                    keys.push(key);
                }
            }
            if next.is_empty() {
                break;
            }
            reading = next;
        }
        if scope.is_some() {
            let mut both: Vec<(PathBuf, String)> = std::mem::take(paths)
                .into_iter()
                .zip(std::mem::take(keys))
                .collect();
            both.sort();
            (*paths, *keys) = both.into_iter().unzip();
        }
        Ok(ControlFlow::Continue(()))
    }

    fn count_unchanged(&self, scan: &mut ScanState) {
        let by_path = bound_by_path(&scan.snapshot);
        let unanswered = &scan.unanswered;
        let waits = |key: &str| {
            by_path
                .get(key)
                .is_some_and(|bound| unanswered.contains(&bound.item_id))
        };
        let mut unchanged = scan.unchanged.len();
        let mut waiting = scan.unchanged.iter().filter(|key| waits(key)).count();
        if let Some(scoping) = &scan.scope {
            let looked: HashSet<&str> = scan.keys.iter().map(String::as_str).collect();
            for key in scan
                .seen
                .iter()
                .filter(|key| !looked.contains(key.as_str()))
            {
                if scoping.inventory.skipped.contains(key) {
                    scan.report.skipped += 1;
                    continue;
                }
                unchanged += 1;
                waiting += usize::from(waits(key));
            }
        }
        scan.report.waiting += waiting;
        scan.report.unchanged += unchanged - waiting;
    }

    fn read_rest(&self, scan: &mut ScanState) -> Result<()> {
        let settle = scan.settle;
        let (settings, catalog, edge_types) = (&scan.settings, &scan.catalog, &scan.edge_types);
        let (snapshot, walked, paths, keys) =
            (&scan.snapshot, &scan.walked, &scan.paths, &scan.keys);
        let (unchanged, embedded) = (&scan.unchanged, &scan.embedded);
        let (early, stats, report) = (&mut scan.early, &mut scan.stats, &mut scan.report);
        let (only_embedded, skipped_keys) = (&mut scan.only_embedded, &mut scan.skipped_keys);
        let bound_paths: HashSet<&str> = snapshot
            .iter()
            .map(|row| row.path.as_str())
            .filter(|path| !is_document(Path::new(path)))
            .collect();
        let by_mark: HashMap<&str, (&str, &str)> = snapshot
            .iter()
            .map(|row| (row.identity.as_deref(), &row.path, row.item_id.as_str()))
            .chain(
                scan.records
                    .iter()
                    .map(|row| (row.identity(), &row.home, row.item_id())),
            )
            .filter_map(|(identity, path, item)| Some((identity?, (path.as_str(), item))))
            .collect();
        let bound = |path: &Path, key: &str| -> Result<bool> {
            if bound_paths.contains(key) {
                return Ok(true);
            }
            let Some((was, item)) = walked
                .opened
                .get(path)
                .map(|captured| captured.metadata.borrow().clone())
                .and_then(|metadata| identity::of(&metadata))
                .or_else(|| walked.unread.get(path).copied())
                .and_then(|found| by_mark.get(found.key().as_str()))
            else {
                return Ok(false);
            };
            Ok(!is_document(Path::new(was)) || self.file_item(item, catalog)?)
        };
        let mut held: Vec<PathBuf> = Vec::new();
        for (path, key) in paths.iter().zip(keys) {
            if unchanged.contains(key) {
                continue;
            }
            if self.pushes(path, settings, catalog) || bound(path, key)? {
                held.push(path.clone());
            } else if embedded.contains(key) {
                only_embedded.insert(key.clone());
                held.push(path.clone());
            } else {
                report.skipped += 1;
                skipped_keys.push(key.clone());
            }
        }
        // Resolved over pushed files only, so a file the folder never touches cannot withhold a note's identity by sharing it.
        let identities = captured_identities(&held, walked);
        let mut files = Vec::new();
        for path in held {
            // Unread bytes still claim their file's identity before another file at its old path can take its item.
            let deferred = || {
                Scanned::deferred(
                    &self.root,
                    &path,
                    identities.get(&path).map(|mark| mark.key()),
                    walked.opened.get(&path),
                )
            };
            let bytes = match early.remove(&path) {
                Some(bytes) => bytes,
                None => {
                    let read = walked
                        .opened
                        .get(&path)
                        .ok_or_else(|| std::io::Error::other("file not opened"))
                        .and_then(|captured| {
                            captured.read_settled(settle.filter(|_| !is_document(&path)))
                        });
                    let bytes = match read {
                        Ok(Some(bytes)) => bytes,
                        Ok(None) => {
                            files.push(deferred()?);
                            report.settling.push(identity::relative(&self.root, &path)?);
                            continue;
                        }
                        Err(_) => {
                            scan.incomplete = true;
                            files.push(deferred()?);
                            continue;
                        }
                    };
                    if let Some(stat) = walked
                        .opened
                        .get(&path)
                        .and_then(|captured| stat_metadata(&captured.metadata.borrow()))
                    {
                        stats.push((identity::relative(&self.root, &path)?, stat));
                    }
                    bytes
                }
            };
            if bytes.is_empty() && !is_document(&path) {
                files.push(deferred()?);
                report.skipped += 1;
                continue;
            }
            let (text, not_text) = kept_text(&path, &bytes);
            let decodes = not_text.is_none();
            let read = (decodes && carries_frontmatter(&path)).then(|| document::read(&text));
            let unreadable = match not_text {
                None => read.as_ref().and_then(|read| {
                    read.unreadable
                        .clone()
                        .or_else(|| fields::read(&read.front, edge_types).err())
                }),
                Some(reason) => Some(reason.to_string()),
            };
            let id = id_named(&path, &bytes, read.as_ref());
            let line = read
                .as_ref()
                .filter(|read| read.unreadable.is_none())
                .and_then(|read| line_of(&read.front));
            let metadata = walked
                .opened
                .get(&path)
                .map(|captured| captured.metadata.borrow().clone());
            files.push(Scanned {
                folded: false,
                key: identity::relative(&self.root, &path)?,
                mark: identities.get(&path).map(|found| found.key()),
                linked: metadata.as_ref().is_some_and(identity::hard_linked),
                born: metadata.as_ref().and_then(identity::born),
                volume: walked
                    .opened
                    .get(&path)
                    .map_or(state::Volume::Unrecorded, |captured| {
                        captured.volume.clone()
                    }),
                executable: self
                    .keeps_permissions()
                    .then(|| metadata.as_ref().is_some_and(|found| executable::of(found))),
                hash: state::hash(&bytes),
                text,
                id,
                line,
                unreadable,
                deferred: false,
                source: Some(bytes),
                path,
            });
        }
        scan.files = files;
        Ok(())
    }

    fn root_left(&self, scan: &mut ScanState) -> ControlFlow<()> {
        match self.root_gone() {
            Some(gone) => {
                scan.report.root_gone = Some(gone);
                ControlFlow::Break(())
            }
            None => ControlFlow::Continue(()),
        }
    }

    fn refresh_catalog(&self, scan: &mut ScanState) -> Result<()> {
        let (files, snapshot) = (&scan.files, &scan.snapshot);
        let changed = files.iter().filter(|file| !file.deferred).any(|file| {
            !snapshot
                .iter()
                .any(|bound| bound.path == file.key && bound.took(&file.hash))
        });
        if changed
            && let Ok(http) = self.core.http()
            && let Ok(fresh) = http.catalog()
        {
            let conn = self.core.conn()?;
            crate::store::replace_catalog(&conn, &fresh)?;
            scan.catalog = crate::catalog::load(&conn)?;
            scan.edge_types = EdgeTypes::load(&conn)?;
        }
        Ok(())
    }

    fn claim_scanned(
        &self,
        scan: &mut ScanState,
        peers: &Peers<'_>,
    ) -> Result<(Vec<Option<Claim>>, Waiting, Vec<state::Bound>)> {
        let undecided = self.carry_before_claim(scan)?;
        let (mut claims, mut waiting, mut replaced) = self.claim(scan, peers, &undecided)?;
        scan.report.unread = waiting.len();
        replaced.retain(|bound| !scan.stale.contains_key(&bound.path));
        for (at, file) in scan.files.iter().enumerate() {
            if let Some(reason) = scan.stale.get(&file.key) {
                claims[at] = None;
                waiting.insert(at, reason.clone());
            }
        }
        Ok((claims, waiting, replaced))
    }

    // Runs before the claim, so whichever item the file at a carried item's path is can be bound there.
    fn carry_before_claim(&self, scan: &mut ScanState) -> Result<HashMap<String, Undecided>> {
        let mut undecided = HashMap::new();
        let displaced: Vec<state::Bound> = {
            let read: HashMap<&str, &Scanned> = scan
                .files
                .iter()
                .map(|file| (file.key.as_str(), file))
                .collect();
            scan.snapshot
                .iter()
                .filter(|bound| {
                    read.get(bound.path.as_str())
                        .is_some_and(|file| file.mark != bound.identity)
                        && !is_read(&scan.files, &bound.item_id, bound.identity.as_deref())
                })
                .cloned()
                .collect()
        };
        if displaced.is_empty() && scan.records.is_empty() {
            return Ok(undecided);
        }
        let carriers = match self.carriers(&scan.walked, &scan.paths, &scan.skipped_keys)? {
            Ok(carriers) => carriers,
            Err((key, error)) => {
                let reason = format!(
                    "{key} cannot be read ({error}), and it may be the file of the item whose path this file took, so this file waits for a scan that reads it"
                );
                for bound in displaced {
                    undecided.insert(
                        bound.path,
                        Undecided {
                            item_id: bound.item_id,
                            reason: reason.clone(),
                            carried: false,
                        },
                    );
                }
                return Ok(undecided);
            }
        };
        for bound in displaced {
            let Some(found) = carriers.carrying(&bound) else {
                continue;
            };
            match self.carry_to(scan, &bound.item_id, &bound.path, found.key, found.identity)? {
                Carry::Elsewhere | Carry::Moved => {}
                Carry::Unsettled => {
                    undecided.insert(
                        bound.path,
                        Undecided {
                            item_id: bound.item_id,
                            reason: unsettled_path(found.key),
                            carried: true,
                        },
                    );
                }
            }
        }
        let volumes = Volumes::default();
        let places = self.places(&volumes);
        let held: HashSet<String> = state::journaled(&*self.core.conn()?)?
            .into_iter()
            .filter(|row| row.away().is_some())
            .map(|row| row.item_id)
            .collect();
        for at in 0..scan.records.len() {
            let record = &scan.records[at];
            let item_id = record.item_id().to_string();
            if scan.found.contains(&item_id) || is_read(&scan.files, &item_id, record.identity()) {
                continue;
            }
            if let Some(found) = carriers.carrying(record) {
                let followed =
                    state::follow_carrier(&*self.core.conn()?, record, found.key, found.identity)?;
                scan.records[at] = followed;
                scan.found.insert(item_id);
            } else if self.carrier_gone(scan, record)
                && !held.contains(&item_id)
                && places
                    .away(record.carrier(), &record.record().volume)
                    .is_none()
            {
                scan.gone.insert(item_id);
            }
        }
        Ok(undecided)
    }

    fn carry_to(
        &self,
        scan: &mut ScanState,
        item_id: &str,
        path: &str,
        carrier: &str,
        identity: Option<&str>,
    ) -> Result<Carry> {
        let conn = self.core.conn()?;
        for other in state::every_bound_to_item(&conn, item_id)? {
            if other.path == path {
                continue;
            }
            if scan.seen.contains(&other.path) {
                return Ok(Carry::Elsewhere);
            }
            if self.unreached(scan, &other.path) {
                return Ok(Carry::Unsettled);
            }
        }
        let Some(carried) = state::carry(&conn, item_id, carrier, identity)? else {
            return Ok(Carry::Unsettled);
        };
        scan.snapshot.retain(|bound| bound.item_id != item_id);
        scan.found.insert(item_id.to_string());
        scan.records.push(carried);
        Ok(Carry::Moved)
    }

    // Not reached is not gone.
    fn unreached(&self, scan: &ScanState, path: &str) -> bool {
        !self.reaches(&scan.lists, path) || scan.walked.passed_over(path)
    }

    // Asked only of a record that no file found carries.
    fn carrier_gone(&self, scan: &ScanState, record: &state::Carried) -> bool {
        if scan.scope.is_some() || scan.incomplete {
            return false;
        }
        let carrier = record.carrier();
        if !state::in_folder(carrier) || scan.seen.contains(carrier) {
            return true;
        }
        !self.unreached(scan, carrier)
            && matches!(self.file_at(&self.root.join(carrier)), Ok(false))
    }

    // A quick pass looks only at files events named, so it cannot tell a file that is gone from one renamed to a name the folder holds or does not send.
    fn walks_first(
        scan: &ScanState,
        claims: &[Option<Claim>],
        waiting: &Waiting,
        replaced: &[state::Bound],
    ) -> bool {
        if !replaced.is_empty() {
            return true;
        }
        let claimed: HashSet<&str> = claims
            .iter()
            .flatten()
            .map(|claim| claim.item_id.as_str())
            .collect();
        let by_path = bound_by_path(&scan.snapshot);
        scan.files.iter().enumerate().any(|(at, file)| {
            if waiting.contains_key(&at) {
                return false;
            }
            let new = claims[at].is_none() && !file.deferred && file.unreadable.is_none();
            let takes_the_path = (new || claims[at].is_some())
                && by_path
                    .get(file.key.as_str())
                    .is_some_and(|bound| !claimed.contains(bound.item_id.as_str()));
            takes_the_path
                || new
                    && scan.records.iter().any(|record| {
                        !scan.found.contains(record.item_id())
                            && marfa_rules::names::same(&record.home, &file.key)
                    })
        })
    }

    // A file read only for an embed that no document shows now is claimed, and then passed over by the queue as one the folder does not send: where another file took its item's path, it carries the item.
    fn carry_left_out(
        &self,
        scan: &mut ScanState,
        claims: &mut [Option<Claim>],
        waiting: &mut Waiting,
        replaced: &mut Vec<state::Bound>,
    ) -> Result<()> {
        for at in 0..scan.files.len() {
            let file = &scan.files[at];
            if !scan.only_embedded.contains(&file.key) || scan.embedded.contains(&file.key) {
                continue;
            }
            let Some(Claim {
                item_id,
                bound: Some(bound),
                left: None,
            }) = &claims[at]
            else {
                continue;
            };
            let (item_id, path) = (item_id.clone(), bound.path.clone());
            let Some(standing) = scan
                .files
                .iter()
                .position(|other| other.key == path)
                .filter(|standing| *standing != at)
            else {
                continue;
            };
            let (carrier, identity) = (file.key.clone(), file.mark.clone());
            match self.carry_to(scan, &item_id, &path, &carrier, identity.as_deref())? {
                Carry::Elsewhere => continue,
                Carry::Moved => claims[at] = None,
                Carry::Unsettled => {
                    claims[standing] = None;
                    waiting.insert(standing, unsettled_path(&carrier));
                }
            }
            replaced.retain(|bound| bound.item_id != item_id);
        }
        Ok(())
    }

    fn give_replaced_beside(&self, scan: &ScanState, replaced: &[state::Bound]) -> Result<()> {
        for bound in replaced {
            // A carried item has its file, and no binding.
            if !scan
                .records
                .iter()
                .any(|record| record.item_id() == bound.item_id)
            {
                self.give_file_beside(&bound.item_id, &bound.path)?;
            }
        }
        Ok(())
    }

    fn follow_embeds_of_documents(
        &self,
        scan: &mut ScanState,
        claims: &[Option<Claim>],
    ) -> Result<()> {
        if scan.shown.is_empty() {
            return Ok(());
        }
        for (file, claim) in scan.files.iter().zip(claims) {
            if let Some(claim) = claim
                && scan.shown.contains_key(&file.key)
                && self.file_item(&claim.item_id, &scan.catalog)?
            {
                scan.shown.remove(&file.key);
            }
        }
        scan.embedded = scan
            .shown
            .values()
            .flatten()
            .filter_map(|embed| match &embed.target {
                Target::At(at) => Some(at.clone()),
                _ => None,
            })
            .collect();
        Ok(())
    }

    fn queue_scanned(
        &self,
        scan: &mut ScanState,
        claims: Vec<Option<Claim>>,
        mut waiting: Waiting,
    ) -> Result<ControlFlow<(), Vec<EdgeWork>>> {
        let (mode, settle) = (scan.mode, scan.settle);
        let reread_embeds = scan.reread_embeds;
        // Before the additions are counted, so a waiting file spends no allowance.
        let mut removal_waits = RemovalWaits::default();
        let mut allowed_waits: Vec<String> = Vec::new();
        let mut waits_new: HashMap<usize, String> = HashMap::new();
        if let Err(error) = self.core.refuse_removing(crate::store::EVERY_ITEM) {
            for at in self.new_files(scan, &claims, &waiting) {
                waits_new.insert(at, error.to_string());
                waiting.insert(at, String::new());
            }
        }
        let held_outside = self.hold_outside(scan, &claims, &waiting)?;
        let held_back = self.hold_additions(scan, &claims, &waiting, &held_outside)?;
        let by_path = bound_by_path(&scan.snapshot);
        let (settings, catalog, edge_types) = (&scan.settings, &scan.catalog, &scan.edge_types);
        let (files, walked) = (&scan.files, &scan.walked);
        let (unanswered, embedded) = (&scan.unanswered, &scan.embedded);
        let (only_embedded, shown) = (&scan.only_embedded, &scan.shown);
        let (report, skipped_keys) = (&mut scan.report, &mut scan.skipped_keys);
        let withheld = self.withheld()?;
        let mut work: Vec<EdgeWork> = Vec::new();
        let mut later: Vec<(Later, EdgeWork)> = Vec::new();
        let mut unsettled: HashSet<String> = HashSet::new();
        let judged_names = OnceCell::new();
        let peers = OnceCell::new();

        let lists = settings.lists()?;
        let follow = |bound: &state::Bound, file: &Scanned| {
            let before = &scan.snapshot;
            self.place_by_text(bound, (file, shown), before, &lists, catalog, &withheld)
        };
        for (at, (file, claim)) in files.iter().zip(claims).enumerate() {
            if let Some(gone) = self.root_gone() {
                report.root_gone = Some(gone);
                return Ok(ControlFlow::Break(()));
            }
            if only_embedded.contains(&file.key) && !embedded.contains(&file.key) {
                report.settling.retain(|path| *path != file.key);
                report.skipped += 1;
                skipped_keys.push(file.key.clone());
                continue;
            }
            if let Some(reason) = waits_new.remove(&at) {
                waiting.remove(&at);
                removal_waits.wait(&file.key, reason, report);
                continue;
            }
            if let Some(reason) = waiting.remove(&at) {
                report.flagged.push(Flagged {
                    path: file.key.clone(),
                    flag: "waiting",
                    reason,
                    item: None,
                    over_limit: false,
                });
                continue;
            }
            if let Some(why) = scan.removing.get(&file.key) {
                report.flagged.push(Flagged {
                    path: file.key.clone(),
                    flag: super::pull::REMOVING,
                    reason: why.clone(),
                    item: by_path
                        .get(file.key.as_str())
                        .map(|bound| bound.item_id.clone()),
                    over_limit: false,
                });
                continue;
            }
            let claim = match self.rename_held_back(claim, &file.key)? {
                Ok(claim) => claim,
                Err(reason) => {
                    removal_waits.wait(&file.key, reason, report);
                    continue;
                }
            };
            if file.deferred {
                let followed = self.follow_unread(file, claim, catalog, &withheld, report);
                removal_waits.of(followed, &file.key, report)?;
                continue;
            }
            let bytes_item = || -> Result<bool> {
                match &claim {
                    Some(claim) => self.file_item(&claim.item_id, catalog),
                    None => Ok(false),
                }
            };
            let settling = settle.is_some_and(|settle| {
                walked
                    .opened
                    .get(&file.path)
                    .is_some_and(|captured| captured.changed_within(settle))
            });
            let emptied = file.source.as_deref().is_some_and(<[u8]>::is_empty);
            if (settling || emptied) && bytes_item()? {
                let unread = Scanned::deferred(
                    &self.root,
                    &file.path,
                    file.mark.clone(),
                    walked.opened.get(&file.path),
                )?;
                let followed = self.follow_unread(&unread, claim, catalog, &withheld, report);
                removal_waits.of(followed, &file.key, report)?;
                if settling {
                    report.settling.push(file.key.clone());
                    unsettled.insert(file.key.clone());
                } else {
                    report.skipped += 1;
                }
                continue;
            }
            if let Some(reason) = &file.unreadable
                && !bytes_item()?
            {
                let held = self.hold_unreadable(file, claim.as_ref(), reason, &withheld);
                if removal_waits.of(held, &file.key, report)?.is_none() {
                    continue;
                }
                report
                    .flagged
                    .push(Flagged::of(&file.key, &Hold::unreadable(reason)));
                continue;
            }
            let mut claim = match claim {
                Some(Claim {
                    item_id,
                    bound: Some(bound),
                    ..
                }) if self.core.get(&item_id)?.is_none() => {
                    if bound.bases.copy_of.is_some() {
                        self.hold_withdrawn_copy(
                            &bound,
                            (&file.key, file.recorded_mark(), &file.hash),
                        )?;
                        report
                            .flagged
                            .push(Flagged::of(&file.key, &Hold::CopyWithdrawn));
                        continue;
                    }
                    if let Some(refused) = bound
                        .writes
                        .refused_state()
                        .filter(|refused| !held_by_removal(refused))
                    {
                        report.flagged.push(Flagged {
                            path: file.key.clone(),
                            flag: "refused",
                            reason: refused.reason.clone(),
                            item: Some(item_id.clone()),
                            over_limit: false,
                        });
                        report.renamed += usize::from(bound.path != file.key);
                        self.follow_refused_state(bound, file)?;
                        continue;
                    }
                    if bound.path == file.key
                        && bound.content_hash == file.hash
                        && self.create_over_limit(&item_id)?.is_none()
                    {
                        let pulls = bound.written_hash.as_deref() == Some(file.hash.as_str()) && {
                            let conn = self.core.conn()?;
                            crate::store::purged(&conn, &item_id)?
                                || crate::store::item_held(&conn, &item_id)?
                        };
                        report.lost += usize::from(!pulls);
                        if !by_path.contains_key(file.key.as_str()) {
                            state::bind(
                                &*self.core.conn()?,
                                &state::Bound {
                                    identity: file.recorded_mark(),
                                    ..bound
                                },
                            )?;
                        }
                        continue;
                    }
                    // Checked and unbound under one lock, so a hold cannot begin between.
                    {
                        let conn = self.core.conn()?;
                        if let Err(error) = crate::store::refuse_removing(&conn, &item_id) {
                            drop(conn);
                            removal_waits.wait(&file.key, error.to_string(), report);
                            continue;
                        }
                        Self::unbind_item_at(&conn, &bound.path, &bound.item_id)?;
                        state::end_carried(&conn, &bound.item_id)?;
                    }
                    self.end_create(&item_id, file, (settings, catalog, edge_types))?;
                    report.requeued += 1;
                    None
                }
                other => other,
            };
            if let Some(Claim {
                bound: Some(bound), ..
            }) = &mut claim
                && bound.writes.refused_edit()
            {
                basing::end_refused(&*self.core.conn()?, bound, file, (catalog, edge_types))?;
            }
            if let Some(Claim {
                item_id,
                bound: Some(bound),
                ..
            }) = &mut claim
                && bound.writes.placement_refused()
            {
                // A file item's bytes are no document, and carry no form.
                let form = match bound.blob {
                    Some(_) => None,
                    None => self.form_for(item_id, &file.document(), edge_types)?,
                };
                self.core.queueing(|tx| {
                    self.place_refused(tx, item_id, &file.key, form, &withheld, &mut bound.writes)
                })?;
                // Kept by item: the path the claim names is the one the file left, which another item's file can have now.
                let conn = self.core.conn()?;
                for mut record in state::records_of(&conn, item_id)? {
                    record.bound.writes = bound.writes.clone();
                    record.keep_writes(&conn)?;
                }
            }
            match claim {
                None if held_outside.contains(&at) || held_back.contains(&at) => {
                    unsettled.insert(file.key.clone());
                }
                None => {
                    let created = self.queue_create(
                        file,
                        (settings, embedded.contains(&file.key)),
                        catalog,
                        edge_types,
                        &withheld,
                        &mut work,
                        &mut report.flagged,
                    );
                    let created = removal_waits.of(created, &file.key, report)?;
                    if created.is_none() {
                        allowed_waits.push(file.key.clone());
                    }
                    if created == Some(true) {
                        report.created += 1;
                        report.warnings.extend(near_limit(
                            &file.key,
                            &file.text,
                            catalog.request_limit(),
                        ));
                    }
                }
                Some(Claim {
                    item_id,
                    bound: None,
                    ..
                }) => {
                    // folder-files/unproven-copy-moved: a file moved here while its copy is still asked for keeps it.
                    if let Some(moved) = peers.get_or_init(|| self.peers()).copy_moved(
                        file.recorded_mark().as_deref(),
                        &item_id,
                        &self.folder,
                    ) && self.core.get(&moved.record.item_id)?.is_none()
                    {
                        let copy = moved.record.item_id.clone();
                        let asked =
                            self.ask_moved_copy(&moved, file, settings, catalog, edge_types);
                        let Some(asked) = removal_waits.of(asked, &file.key, report)? else {
                            continue;
                        };
                        // folder-files/unproven-copy-moved-edit
                        let edited =
                            state::bound_at(&*self.core.conn()?, &file.key)?.filter(|bound| {
                                asked && bound.item_id == copy && bound.content_hash != file.hash
                            });
                        let Some(bound) = edited else {
                            report.unchanged += 1;
                            continue;
                        };
                        let updated = self.queue_update(
                            &copy,
                            Some(&bound),
                            file,
                            None,
                            catalog,
                            edge_types,
                            &mut work,
                            &mut report.flagged,
                        );
                        match removal_waits.of(updated, &file.key, report)? {
                            Some(true) => report.updated += 1,
                            Some(false) => report.unchanged += 1,
                            None => {}
                        }
                        continue;
                    }
                    // A file moved here from another directory on this machine brings that directory's record of it.
                    let carried = peers.get_or_init(|| self.peers()).record_of(
                        (file.recorded_mark().as_deref(), &file.hash),
                        &item_id,
                        &self.folder,
                    );
                    if let Some(theirs) = carried {
                        // folder-files/unproven-held: a file held where it was stays held here until it is judged.
                        if let Some(hold) = theirs.held.clone().filter(|_| theirs.unproven()) {
                            let beside = self.replaced_at(&file.key, &item_id)?;
                            state::bind(
                                &*self.core.conn()?,
                                &state::Bound {
                                    path: file.key.clone(),
                                    identity: file.recorded_mark(),
                                    content_hash: file.hash.clone(),
                                    writes: state::Writes {
                                        beside,
                                        ..state::Writes::default()
                                    },
                                    written_hash: None,
                                    ..theirs
                                },
                            )?;
                            report.flagged.push(Flagged::of(&file.key, &hold));
                            report.unchanged += 1;
                            continue;
                        }
                        if let Some(other) = self.replaced_at(&file.key, &item_id)? {
                            self.give_file_beside(&other, &file.key)?;
                        }
                        let writes = self.take_over(&theirs);
                        let Some(writes) = removal_waits.of(writes, &file.key, report)? else {
                            continue;
                        };
                        // Written bytes and own lines are judged against this folder's render, not the other's.
                        let bound = state::Bound {
                            path: file.key.clone(),
                            identity: file.recorded_mark(),
                            writes,
                            written_hash: None,
                            ..theirs
                        };
                        let updated = self.queue_update(
                            &item_id,
                            Some(&bound),
                            file,
                            None,
                            catalog,
                            edge_types,
                            &mut work,
                            &mut report.flagged,
                        );
                        match removal_waits.of(updated, &file.key, report)? {
                            None => continue,
                            Some(true) => report.updated += 1,
                            Some(false) => report.unchanged += 1,
                        }
                        let placed = self.place(&item_id, &file.key, &withheld);
                        removal_waits.of(placed, &file.key, report)?;
                        continue;
                    }
                    let held = self.hold_unbound(
                        &item_id,
                        file,
                        (catalog, edge_types, &judged_names),
                        &mut work,
                        &mut report.flagged,
                    );
                    if removal_waits.of(held, &file.key, report)?.is_some() {
                        report.unchanged += 1;
                    }
                }
                Some(Claim {
                    item_id,
                    bound: Some(bound),
                    left,
                }) if bound.path == file.key
                    && left.as_ref().is_none_or(|left| *left == file.key) =>
                {
                    if bound.took(&file.hash) && !held_until_reread(&bound) {
                        let waiting = unanswered.contains(&item_id);
                        let mut bound = bound;
                        // folder-files/unproven-executable-baseline: a permission changed since binding is the person's, and is sent from now on.
                        if bound.bases.executable.is_some()
                            && file.executable != bound.bases.executable
                        {
                            bound.bases.executable = None;
                            state::bind(&*self.core.conn()?, &bound)?;
                        }
                        // folder-files/unproven-executable-left
                        if let Some(runs) = file.executable
                            && !bound.unproven()
                            // The next save of the file carries the permission too.
                            && !bound.writes.refused_edit()
                            && let Some(held) = self.core.get(&item_id)?
                            && bytes_of(&held, catalog).is_some()
                            && executable::held(&held) != runs
                            && bound.bases.executable != Some(runs)
                        {
                            let updated = self.queue_update_file(
                                &bound,
                                file,
                                &held,
                                catalog,
                                edge_types,
                                &mut report.flagged,
                            );
                            if removal_waits.of(updated, &file.key, report)?.is_some() {
                                report.updated += 1;
                            }
                            continue;
                        }
                        let reread = reread_embeds
                            && (shown.contains_key(&file.key)
                                || bound.lines.iter().any(|line| {
                                    line.edge_type == embeds::ATTACHMENT_EDGE
                                        && line.end == marfa_rules::catalog::End::To
                                }));
                        let unchanged = || -> Result<EdgeWork> {
                            let mut pending = self.edge_work(file, &item_id, Some(&bound))?;
                            pending.unchanged = true;
                            // folder-documents/embed-rederived
                            if reread {
                                let embeds = pending.had_embeds.iter().map(|id| state::Line {
                                    edge_type: super::LINK_EDGE.into(),
                                    end: marfa_rules::catalog::End::From,
                                    other: id.clone(),
                                });
                                pending.ask_again.extend(embeds);
                            }
                            pending.refused_lookups = bound.writes.refused_lookups.clone();
                            Ok(pending)
                        };
                        match edges_again(&bound) {
                            Again::Now => work.push(unchanged()?),
                            _ if reread => work.push(unchanged()?),
                            again => {
                                let waits = Later::of(
                                    again,
                                    &bound.writes.awaited,
                                    shown.get(&file.key).map_or(&[], Vec::as_slice),
                                );
                                if waits != Later::default() {
                                    later.push((waits, unchanged()?));
                                }
                            }
                        }
                        // An editor's atomic save gives the same bytes a new inode, so a stale record would lose the next rename.
                        let recorded = file.recorded_mark();
                        if bound.identity != recorded
                            || by_path.get(file.key.as_str()).is_none_or(|row| {
                                row.item_id != item_id
                                    || row.writes.renamed_from.is_some()
                                    || row.writes.refused != bound.writes.refused
                            })
                        {
                            let conn = self.core.conn()?;
                            state::bind(
                                &conn,
                                &state::Bound {
                                    identity: recorded,
                                    ..bound
                                },
                            )?;
                        }
                        if waiting {
                            report.waiting += 1;
                        } else {
                            report.unchanged += 1;
                        }
                        continue;
                    }
                    let followed = follow(&bound, file);
                    if removal_waits.of(followed, &file.key, report)?.is_none() {
                        continue;
                    }
                    let updated = self.queue_update(
                        &item_id,
                        Some(&bound),
                        file,
                        None,
                        catalog,
                        edge_types,
                        &mut work,
                        &mut report.flagged,
                    );
                    match removal_waits.of(updated, &file.key, report)? {
                        None => {}
                        Some(true) => {
                            report.updated += 1;
                            report
                                .warnings
                                .extend(self.size_warning(file, &item_id, catalog)?);
                            if !file.folded {
                                state::clear_moved_from(&*self.core.conn()?, &item_id)?;
                            }
                        }
                        Some(false) => report.unchanged += 1,
                    }
                }
                Some(Claim {
                    bound: Some(bound), ..
                }) if bound.unproven() => {
                    self.follow_unproven(&bound, file)?;
                    report.renamed += 1;
                }
                Some(claim) => {
                    let Some(bound) = claim.leaving() else {
                        continue;
                    };
                    let item_id = claim.item_id;
                    // First, and until the last write binds the file, so a scan that stops between finds the rename again.
                    self.keep_renamed(&bound, file)?;
                    if let Err(error) = self.core.refuse_removing(&item_id) {
                        removal_waits.wait(&file.key, error.to_string(), report);
                        continue;
                    }
                    state::note_left(&*self.core.conn()?, &self.folder, &item_id, &bound.path)?;
                    // folder-files/placement-before-title
                    let placed = self.place(&item_id, &file.key, &withheld);
                    if removal_waits.of(placed, &file.key, report)?.is_none() {
                        continue;
                    }
                    state::clear_moved_from(&*self.core.conn()?, &item_id)?;
                    let document = (carries_frontmatter(&file.path)
                        && !self.file_item(&item_id, catalog)?)
                    .then(|| file.document());
                    let mut retitle =
                        self.renamed_title(&item_id, &bound, file, document.as_ref(), catalog)?;
                    // A title typed in the line in the same pass goes first, so the item's history holds it as well as the name's.
                    let mut typed = retitle
                        .as_ref()
                        .zip(document.as_ref())
                        .and_then(|(retitle, document)| typed_title(&bound, document, retitle));
                    let refused = retitle.as_ref().and_then(|retitle| {
                        let mut titles = typed.iter().chain([&retitle.title]);
                        titles
                            .find(|title| retitle.refusal(title, catalog).is_some())
                            .cloned()
                    });
                    // It goes in the save's own edit, so the record keeps all that the refused save changed.
                    if let Some(title) = &refused {
                        retitle
                            .iter_mut()
                            .for_each(|retitle| retitle.title.clone_from(title));
                        typed = None;
                    }
                    let mut bound = bound;
                    let titled = match (&retitle, &typed) {
                        (Some(retitle), Some(typed)) => {
                            let queued = self.queue_title(&item_id, retitle, typed, file.line);
                            match removal_waits.of(queued, &file.key, report)? {
                                Some(queued) => queued,
                                None => continue,
                            }
                        }
                        _ => None,
                    };
                    if let Some(id) = titled {
                        bound.writes.queued.push(state::Queued {
                            id,
                            save: bound.writes.save + 1,
                            line: None,
                            default: false,
                        });
                    }
                    let rewritten = retitle
                        .as_ref()
                        .filter(|_| mode == Files::Write && refused.is_none())
                        .and_then(|retitle| self.retitle_file(file, retitle));
                    let sent_title = retitle.as_ref().filter(|_| rewritten.is_none());
                    if rewritten.is_some() {
                        unsettled.insert(file.key.clone());
                    }
                    let file = rewritten.as_ref().unwrap_or(file);
                    let followed = follow(&bound, file);
                    if removal_waits.of(followed, &file.key, report)?.is_none() {
                        continue;
                    }
                    let updated = self.queue_update(
                        &item_id,
                        Some(&bound),
                        file,
                        sent_title,
                        catalog,
                        edge_types,
                        &mut work,
                        &mut report.flagged,
                    );
                    match removal_waits.of(updated, &file.key, report)? {
                        None => continue,
                        Some(true) => report
                            .warnings
                            .extend(self.size_warning(file, &item_id, catalog)?),
                        Some(false) => {}
                    }
                    report.renamed += 1;
                }
            }
        }
        // After every create of the pass, so a name made in it resolves and a file sent in it is bound.
        let now = state::copy_moment(&*self.core.conn()?)?;
        for (waits, pending) in later {
            if waits.over(&*self.core.conn()?, &now)? {
                work.push(pending);
            }
        }
        unsettled.extend(removal_waits.0.iter().cloned());
        scan.stats.retain(|(key, _)| !unsettled.contains(key));
        {
            let scanned: HashSet<&str> = files.iter().map(|file| file.key.as_str()).collect();
            let conn = self.core.conn()?;
            // A missing file's delete a hold put off is waited on until the sweep sends it.
            let journaled: HashSet<String> = state::journaled(&conn)?
                .into_iter()
                .map(|row| row.path)
                .collect();
            let mut waits: Vec<String> = state::removal_waits(&conn)?
                .into_iter()
                .filter(|path| !scanned.contains(path.as_str()))
                .filter(|path| {
                    scan.incomplete || scan.seen.contains(path) || journaled.contains(path)
                })
                .chain(removal_waits.0)
                .collect();
            waits.sort();
            waits.dedup();
            state::set_removal_waits(&conn, &waits)?;
            if !allowed_waits.is_empty() {
                // Let in once already, so the hold spends none of the allowance.
                let mut allowed = state::additions_allowed(&conn)?;
                allowed.extend(allowed_waits);
                allowed.sort();
                allowed.dedup();
                state::set_additions_allowed(&conn, &allowed)?;
            }
        }

        Ok(ControlFlow::Continue(work))
    }

    fn queue_edge_work(&self, scan: &mut ScanState, mut work: Vec<EdgeWork>) -> Result<()> {
        let (catalog, edge_types) = (&scan.catalog, &scan.edge_types);
        let (shown, report) = (&mut scan.shown, &mut scan.report);
        // Every file is bound now, so a link naming one that arrived in the same scan resolves.
        let mut resolver = Resolver::new(&self.core, catalog, &BoundFiles, &crate::NEVER_STOPPED);
        let now = state::copy_moment(&*self.core.conn()?)?;
        for pending in &mut work {
            pending.embeds = shown.remove(&pending.path).unwrap_or_default();
            if self.copy_with_body(&pending.path, catalog)?.is_some() {
                pending.leave_body();
            }
        }
        let names: Vec<String> = work
            .iter()
            .flat_map(|pending| pending.lookup_names(edge_types))
            .collect();
        let _ = resolver.prefetch(names.iter().map(String::as_str));
        for pending in work {
            let mut queued = Vec::new();
            let judged = self.queue_edges(
                &pending,
                edge_types,
                catalog,
                &mut resolver,
                &mut queued,
                None,
            );
            if let Err(error) = &judged
                && error.is_copy_wide()
            {
                return judged.map(|_| ());
            }
            self.record_edges(&pending, judged, queued, &now, report)?;
        }
        self.link_copies(&mut report.flagged)?;
        report.lookup_refused = resolver.refused_call().map(str::to_string);
        report.lookup_answered = resolver.answered();
        report.limited = resolver.limited();

        Ok(())
    }

    /// Records on the file's binding what queueing its edge lines settled, with the writes queued for them.
    pub(super) fn record_edges(
        &self,
        pending: &EdgeWork,
        judged: Result<lines::Outcome>,
        queued: Vec<String>,
        now: &str,
        report: &mut ScanReport,
    ) -> Result<()> {
        let rejudged = judged.is_ok();
        if judged.as_ref().is_err_and(removal_holds) {
            state::add_removal_wait(&*self.core.conn()?, &pending.path)?;
        }
        let mut outcome = judged.unwrap_or_else(|error| lines::Outcome {
            links: pending.had_links.clone(),
            embedded: pending.had_embeds.clone(),
            linked: Vec::new(),
            unattached: pending.had_unattached.clone(),
            lines: pending.had_lines.clone(),
            held: Some(Hold::edges_failed(&error)),
            refused: Vec::new(),
            embeds: Vec::new(),
            awaited: Vec::new(),
            refused_lookups: pending.refused_lookups.clone(),
            unmatched: false,
            unsent: None,
        });
        report.embeds.extend(
            outcome
                .embeds
                .iter()
                .map(|reason| embeds::reported(&pending.path, reason.clone())),
        );
        let conn = self.core.conn()?;
        if let Some(bound) = state::bound_at(&conn, &pending.path)? {
            if let Some(held) = &outcome.held {
                report.flagged.push(Flagged::of(&pending.path, held));
            }
            if let Some(reason) = &outcome.unsent {
                report.flagged.push(Flagged {
                    path: pending.path.clone(),
                    flag: "behind",
                    reason: reason.clone(),
                    item: None,
                    over_limit: false,
                });
            }
            let mut writes = bound.writes.clone();
            writes.links_due = (pending.part == lines::Part::Front)
                .then(|| writes.links_due.take().unwrap_or_default());
            match pending.part {
                lines::Part::Whole => {}
                lines::Part::Front => {
                    outcome.links.clone_from(&bound.links);
                    outcome.embedded.clone_from(&bound.embeds);
                    outcome.unattached.clone_from(&bound.writes.unattached);
                }
                lines::Part::Body | lines::Part::Known => outcome.lines.clone_from(&bound.lines),
            }
            // The lines of the frontmatter were read before the body.
            let kept = (pending.part == lines::Part::Body && outcome.held.is_none())
                .then(|| bound.held.clone())
                .flatten();
            // folder-documents/old-buffer-edges: what an edge work that could not run left proves nothing new.
            let record = match super::shown::shown(&conn, &bound.item_id)? {
                Some(mut record) if rejudged && pending.part != lines::Part::Body => {
                    let kept = match pending.names_original {
                        true => &mut record.original,
                        false => &mut record.edges,
                    };
                    *kept = kept.as_ref().map(|kept| kept.saved(&outcome.lines));
                    Some(record)
                }
                _ => None,
            };
            if kept.is_none() {
                writes.rejudge = outcome.held.as_ref().map(|_| {
                    if outcome.unmatched {
                        state::Rejudge::Moved(now.to_string())
                    } else {
                        state::Rejudge::FileChanged
                    }
                });
            }
            writes.refused_lookups = outcome.refused_lookups;
            writes.unattached = outcome.unattached;
            if rejudged {
                writes.awaited = outcome.awaited;
            }
            let held = outcome.held.or(kept);
            let save = writes.save;
            writes
                .queued
                .extend(queued.into_iter().map(|id| state::Queued {
                    id,
                    save,
                    line: None,
                    default: false,
                }));
            writes.linked.extend(outcome.linked);
            writes.refused.retain(|refused| match &refused.change {
                state::Change::Edge { .. } if rejudged && copy_refused(refused) => false,
                state::Change::Edge { line, shown } => outcome.lines.contains(line) == *shown,
                _ => true,
            });
            for (line, error) in outcome.refused {
                let change = state::Change::Edge { line, shown: true };
                let refused = state::Refused::by_copy(change, save, &error);
                report.flagged.push(Flagged {
                    path: pending.path.clone(),
                    flag: "refused",
                    reason: refused.reason.clone(),
                    item: None,
                    over_limit: false,
                });
                // An edge of a conflicted copy is no line of this file's.
                if pending.part == lines::Part::Body {
                    continue;
                }
                writes.keep_refused(refused);
            }
            let tx = conn.unchecked_transaction()?;
            if let Some(record) = &record {
                super::shown::keep(&tx, &bound.item_id, record)?;
            }
            state::bind(
                &tx,
                &state::Bound {
                    links: outcome.links,
                    embeds: outcome.embedded,
                    lines: outcome.lines,
                    held,
                    writes,
                    ..bound
                },
            )?;
            tx.commit()?;
        }
        Ok(())
    }

    /// Records the size and time each file had before its read.
    fn record_stats(&self, scan: &ScanState) -> Result<()> {
        let conn = self.core.conn()?;
        state::set_stats(&conn, &scan.stats, scan.full)?;
        if !scan.incomplete {
            state::prune_unheld(&conn, &scan.seen)?;
        }
        let stats: HashMap<&str, &str> = scan
            .stats
            .iter()
            .map(|(key, stat)| (key.as_str(), stat.as_str()))
            .collect();
        let mut last = self.last_reads.lock().expect("last reads lock");
        if scan.full {
            last.clear();
        }
        for file in &scan.files {
            last.remove(&file.key);
            if file.deferred || file.folded {
                continue;
            }
            if let Some(stat) = stats.get(file.key.as_str())
                && let Some(captured) = scan.walked.opened.get(&file.path)
                && let Some(read) =
                    super::health::LastRead::of(captured, stat, &file.hash, scan.began)
            {
                last.insert(file.key.clone(), read);
            }
        }
        Ok(())
    }

    // A file renamed while its removal waits goes on waiting at its new path.
    fn follow_paused(&self, snapshot: &[state::Bound]) -> Result<()> {
        let conn = self.core.conn()?;
        let mut paused = state::unanswered(&conn, state::Removal::Pull)?;
        if paused.is_empty() {
            return Ok(());
        }
        let before = bound_by_path(snapshot);
        for path in &mut paused {
            if let Some(was) = before.get(path.as_str())
                && let Some(now) = state::bound_to_item(&conn, &was.item_id)?
            {
                *path = now.path;
            }
        }
        state::set_paused(&conn, state::Removal::Pull, &paused)
    }

    fn sweep(&self, scan: &mut ScanState, peers: &Peers<'_>) -> Result<ControlFlow<()>> {
        self.follow_paused(&scan.snapshot)?;
        let removing = std::mem::take(&mut scan.removing);
        let quick = scan.scope.is_some();
        let mut incomplete = scan.incomplete;
        let mut carriers: Option<Carriers> = None;
        let mut uncarried = 0;
        let volumes = std::mem::take(&mut scan.walked.volumes);
        // Before a place is looked at, which can add a volume that the walk passed over.
        let walked = volumes.ids();
        let places = self.places(&volumes);
        let captured = |path: &str| scan.walked.opened.get(&self.root.join(path));
        self.record_volumes(captured, scan.walked.crossed)?;
        // Journaled rather than deleted: the first half of a rename looks exactly like a delete.
        let bound = state::bound_paths(&*self.core.conn()?)?;
        let journaled: HashMap<(String, String), Option<state::Kept>> = {
            let conn = self.core.conn()?;
            state::journaled(&conn)?
                .into_iter()
                .map(|row| ((row.path, row.item_id), row.kept))
                .collect()
        };
        let present: HashSet<String> = bound
            .iter()
            .filter(|(path, _)| scan.seen.contains(path))
            .map(|(_, item_id)| item_id.clone())
            .collect();
        for (path, item_id) in bound {
            let row = journaled.get(&(path.clone(), item_id.clone()));
            let held = row.is_some();
            let held_away = row
                .and_then(Option::as_ref)
                .is_some_and(|kept| kept.away().is_some());
            let stands = scan.seen.contains(&path);
            if stands && !held {
                continue;
            }
            if let Some(gone) = self.root_gone() {
                scan.report.root_gone = Some(gone);
                return Ok(ControlFlow::Break(()));
            }
            if let Some(why) = removing.get(&path) {
                if held {
                    state::journal_clear(&*self.core.conn()?, &path, &item_id)?;
                }
                scan.report.flagged.push(Flagged {
                    path: path.clone(),
                    flag: super::pull::REMOVING,
                    reason: why.clone(),
                    item: Some(item_id.clone()),
                    over_limit: false,
                });
                continue;
            }
            if stands {
                state::journal_clear(&*self.core.conn()?, &path, &item_id)?;
                continue;
            }
            // Not reached is not gone: the item of an unreadable or passed-over file is not trashed.
            if self.unreached(scan, &path) {
                if held && !matches!(row, Some(Some(state::Kept::Unsure(_)))) {
                    let conn = self.core.conn()?;
                    state::journal_clear(&conn, &path, &item_id)?;
                }
                // The file another directory binds by its identity has left this path, whether or not this pass reads it.
                if let Some(bound) = self.copy_bound_at(&path, &item_id)?
                    && matches!(self.copy_taken(&bound, peers)?, Ok(Some((true, _))))
                {
                    self.let_go_copy_asked(&bound, Letting::Sweep, true)?;
                }
                scan.report.unreached += 1;
                continue;
            }
            if present.contains(&item_id) {
                let conn = self.core.conn()?;
                state::unbind(&conn, &path)?;
                state::journal_clear(&conn, &path, &item_id)?;
                continue;
            }
            // A quick pass learns nothing new of it, and walks once its place can be read again.
            if quick && held_away {
                continue;
            }
            let Some(bound) = state::bound_at(&*self.core.conn()?, &path)?
                .filter(|bound| bound.item_id == item_id)
            else {
                continue;
            };
            // An unread part of the inventory may hold a file moved from any path, so no missing path proves a deletion this pass.
            if incomplete {
                if !held_away && bound.content_hash != super::removal::PUT_BACK {
                    self.keep_for_place(scan, &places, &HashSet::new(), &bound, row)?;
                }
                continue;
            }
            // Its file is here under another name, and waits there to be taken.
            if self.waits_elsewhere(scan, &item_id, bound.identity.as_deref()) {
                state::journal_clear(&*self.core.conn()?, &path, &item_id)?;
                continue;
            }
            let carriers = match carriers {
                Some(ref carriers) => carriers,
                None => match self.carriers(&scan.walked, &scan.paths, &scan.skipped_keys)? {
                    Ok(found) => carriers.insert(found),
                    Err((key, error)) => {
                        scan.report.flagged.push(Flagged {
                            path: key,
                            flag: "unreadable",
                            reason: format!(
                                "{error}, so this pass journals no missing file until it can be read"
                            ),
                            item: None,
                            over_limit: false,
                        });
                        incomplete = true;
                        continue;
                    }
                },
            };
            // Any of its bindings can hold the identity its file kept.
            let halves = state::every_bound_to_item(&*self.core.conn()?, &item_id)?;
            if let Some(found) = halves.iter().find_map(|half| carriers.carrying(half)) {
                let (carrier, identity) = (found.key.to_string(), found.identity);
                if !matches!(
                    self.carry_to(scan, &item_id, &path, &carrier, identity)?,
                    Carry::Moved
                ) {
                    // No row, so nothing lets the item go while its file is in the folder.
                    state::journal_clear(&*self.core.conn()?, &path, &item_id)?;
                    uncarried += 1;
                }
                continue;
            }
            // folder-guards/restore-interrupted-kept, folder-files/missing-file-held-write-back-kept: a file marked to be put back is not yet written.
            if bound.content_hash == super::removal::PUT_BACK {
                if held {
                    state::journal_clear(&*self.core.conn()?, &path, &item_id)?;
                }
                continue;
            }
            if held_away || self.keep_for_place(scan, &places, &walked, &bound, row)? {
                continue;
            }
            if quick && !held {
                scan.walk_again = true;
                continue;
            }
            state::journal_missing(&*self.core.conn()?, &path, &item_id)?;
            if !held && let Err(why) = peers.remember() {
                let kept = state::Kept::Unsure(state::Unsure::why(why));
                state::journal_keep(&*self.core.conn()?, &path, &item_id, Some(&kept))?;
            }
            // A copy not yet sent is withdrawn before a drain can send it for a file that is gone.
            if let Some(bound) = self.copy_bound_at(&path, &item_id)? {
                match self.copy_taken(&bound, peers)? {
                    Ok(Some((true, _))) => {
                        self.let_go_copy_asked(&bound, Letting::Sweep, true)?;
                    }
                    Ok(Some((false, Taken::Copy))) => {}
                    Err(unsure) => {
                        let kept = state::Kept::Unsure(unsure);
                        state::journal_keep(&*self.core.conn()?, &path, &item_id, Some(&kept))?;
                    }
                    _ if self.copy_unsent(&bound)? => {
                        self.let_go_copy_asked(&bound, Letting::Sweep, false)?;
                    }
                    _ => {}
                }
            }
            scan.report.missing += 1;
        }
        if scan.walk_again {
            return Ok(ControlFlow::Continue(()));
        }
        if !quick && self.root_gone().is_none() {
            scan.report.missing += self.settle_records(scan, carriers, &places)?;
        }
        scan.report.carried = state::every_carried(&*self.core.conn()?)?.len() + uncarried;
        if !incomplete && self.root_gone().is_none() {
            scan.report.swept = true;
            if scan.journal == Journal::Sweep {
                scan.walk_again = !self.sweep_journal(scan, peers)?;
            }
        } else {
            self.note_kept_look_passed()?;
        }
        Ok(ControlFlow::Continue(()))
    }

    // Whether the place of a missing file decides it: the file is held, or its removal waits for a volume that `walked` does not name.
    fn keep_for_place(
        &self,
        scan: &mut ScanState,
        places: &Places<'_>,
        walked: &HashSet<String>,
        bound: &state::Bound,
        row: Option<&Option<state::Kept>>,
    ) -> Result<bool> {
        let (path, item_id) = (&bound.path, &bound.item_id);
        let Some(away) = places.away(path, &bound.volume) else {
            return Ok(false);
        };
        if row.is_none() || matches!(row, Some(None)) && away.linked() {
            detached::note(&mut scan.unread, path, &away);
            let conn = self.core.conn()?;
            let tx = conn.unchecked_transaction()?;
            state::journal_missing(&tx, path, item_id)?;
            let kept = state::Kept::Unsure(away);
            state::journal_keep(&tx, path, item_id, Some(&kept))?;
            tx.commit()?;
        } else if away.linked() {
            return Ok(false);
        } else if matches!(&bound.volume, state::Volume::Mounted { id, .. } if walked.contains(id))
        {
            // It was gone before its volume was mounted at another directory, so its old place decides nothing more.
            let file = state::FileVolume::of(bound);
            state::set_volume(&*self.core.conn()?, &file, &places.volume(path))?;
            return Ok(false);
        } else {
            scan.waits.insert((path.clone(), item_id.clone()));
            scan.report.missing += 1;
        }
        Ok(true)
    }

    fn waits(scan: &ScanState, key: &str) -> bool {
        scan.report.flagged.iter().any(|flagged| {
            flagged.path == key && matches!(flagged.flag, "waiting" | super::pull::REMOVING)
        })
    }

    fn waits_elsewhere(&self, scan: &ScanState, item_id: &str, identity: Option<&str>) -> bool {
        scan.files.iter().any(|file| {
            (file.id.as_deref() == Some(item_id)
                || file.id.is_none() && identity.is_some() && file.mark.as_deref() == identity)
                && Self::waits(scan, &file.key)
        })
    }

    // Runs once every file of the pass is bound. Latest first: of two items carried from one path, the last one bound there is missing there.
    fn settle_records(
        &self,
        scan: &mut ScanState,
        carriers: Option<Carriers>,
        places: &Places<'_>,
    ) -> Result<usize> {
        let mut missing = 0;
        let held: HashSet<String> = state::journaled(&*self.core.conn()?)?
            .into_iter()
            .filter(|row| row.away().is_some())
            .map(|row| row.item_id)
            .collect();
        for item_id in scan.found.intersection(&held) {
            state::journal_clear_away(&*self.core.conn()?, item_id)?;
        }
        let mut records: Vec<state::Carried> = state::every_carried(&*self.core.conn()?)?
            .into_iter()
            .filter(|record| !scan.found.contains(record.item_id()))
            .collect();
        if records.is_empty() {
            return Ok(missing);
        }
        // Read again: the queue passed over files an earlier look counted as read.
        let carriers = match carriers {
            Some(carriers) => carriers,
            None => match self.carriers(&scan.walked, &scan.paths, &scan.skipped_keys)? {
                Ok(carriers) => carriers,
                Err(_) => return Ok(missing),
            },
        };
        records.sort_by(|a, b| (&b.since, b.item_id()).cmp(&(&a.since, a.item_id())));
        for record in records {
            let item_id = record.item_id();
            if let Some(found) = carriers.carrying(&record) {
                let conn = self.core.conn()?;
                state::follow_carrier(&conn, &record, found.key, found.identity)?;
                state::journal_clear_away(&conn, item_id)?;
                continue;
            }
            let carrier = record.carrier();
            if held.contains(item_id)
                || state::in_folder(carrier) && self.unreached(scan, carrier)
                || self.waits_elsewhere(scan, item_id, record.identity())
            {
                continue;
            }
            if let Some(away) = places.away(carrier, &record.record().volume) {
                detached::note(&mut scan.unread, carrier, &away);
                state::hold_carried(&*self.core.conn()?, &record, carrier, away)?;
                continue;
            }
            if !self.carrier_gone(scan, &record) {
                continue;
            }
            let standing = scan
                .seen
                .iter()
                .find(|key| marfa_rules::names::same(key, &record.home));
            let overwritten = scan.seen.contains(record.carrier());
            let replaced = overwritten || is_read(&scan.files, item_id, record.identity());
            let conn = self.core.conn()?;
            let tx = conn.unchecked_transaction()?;
            if state::carried(&tx, item_id)?.as_ref() != Some(&record) {
                continue;
            }
            let taken = state::bound_paths(&tx)?
                .iter()
                .any(|(path, _)| marfa_rules::names::same(path, &record.home));
            let undecided = !taken
                && standing.is_some_and(|key| {
                    Self::waits(scan, key)
                        || scan.files.iter().any(|file| {
                            file.key == *key && (file.deferred || file.unreadable.is_some())
                        })
                });
            if undecided {
                continue;
            }
            if taken || replaced || standing.is_some() {
                state::release_unsure(
                    &tx,
                    &record,
                    &format!(
                        "its file was last at {}, {}, and {}, so Marfa cannot tell whether it was deleted",
                        record.carrier(),
                        if overwritten {
                            "where another file is now"
                        } else {
                            "which is gone"
                        },
                        if taken || standing.is_some() {
                            "another file is at its path"
                        } else if overwritten {
                            "no file is at its path"
                        } else {
                            "the file that carried it holds another item now"
                        }
                    ),
                )?;
            } else {
                state::release_home(&tx, &record, places.volume(&record.home))?;
                missing += 1;
            }
            tx.commit()?;
        }
        Ok(missing)
    }

    fn carriers(
        &self,
        walked: &Walked,
        paths: &[PathBuf],
        skipped: &[String],
    ) -> Result<std::result::Result<Carriers, (String, std::io::Error)>> {
        let read: HashSet<&PathBuf> = paths.iter().collect();
        let mut files = Vec::new();
        for path in walked.files.iter().filter(|path| !read.contains(path)) {
            files.push((path.clone(), identity::relative(&self.root, path)?, true));
        }
        files.extend(
            skipped
                .iter()
                .map(|key| (self.root.join(key), key.clone(), false)),
        );
        let owners = state::identity_owners(&*self.core.conn()?)?;
        Ok(Carriers::of(
            walked,
            owners,
            files
                .iter()
                .map(|(path, key, read_id)| (path.as_path(), key.as_str(), *read_id)),
        ))
    }

    /// Never a new item, and never a byte of the item's file lost: that file is renamed aside, checked, then removed.
    fn fold_stale_saves(
        &self,
        files: &mut Vec<Scanned>,
        snapshot: &[state::Bound],
        seen: &mut HashSet<String>,
        mode: Files,
    ) -> Result<HashMap<String, String>> {
        let mut waiting = HashMap::new();
        let (moved, mut held) = {
            let conn = self.core.conn()?;
            (state::moved_from(&conn)?, state::stale_waits(&conn)?)
        };
        for path in held.keys() {
            if !self.exists(self.root.join(path)) {
                state::clear_stale_wait(&*self.core.conn()?, path)?;
            }
        }
        held.retain(|path, _| self.exists(self.root.join(path)));
        if moved.is_empty() && held.is_empty() {
            return Ok(waiting);
        }
        let mut at = 0;
        while at < files.len() {
            let file = &files[at];
            if let Some(wait) = held.get(&file.key) {
                if wait.hash == file.hash {
                    let saved = file
                        .id
                        .as_deref()
                        .and_then(|id| snapshot.iter().find(|row| row.item_id == id));
                    if mode == Files::Write && saved.is_none_or(|row| row.path != file.key) {
                        let saved = saved.map_or("", |row| row.item_id.as_str());
                        for item_id in self.wanting_held_path(snapshot, &file.key, saved)? {
                            self.give_file_beside(&item_id, &file.key)?;
                        }
                    }
                    waiting.insert(file.key.clone(), wait.reason.clone());
                    at += 1;
                    continue;
                }
                state::clear_stale_wait(&*self.core.conn()?, &file.key)?;
            }
            let Some(bound) = file
                .id
                .as_deref()
                .filter(|_| {
                    !file.deferred && file.unreadable.is_none() && carries_frontmatter(&file.path)
                })
                .and_then(|id| Some((moved.get(id)?, id)))
                .filter(|(from, _)| {
                    file.line.is_some_and(|line| line <= from.version)
                        && from
                            .paths
                            .iter()
                            .any(|path| self.one_name_on_volume(path, &file.key))
                })
                .and_then(|(_, id)| snapshot.iter().find(|row| row.item_id == id))
                .filter(|bound| {
                    bound.path != file.key
                        && (bound.identity.is_none() || bound.identity != file.mark)
                })
            else {
                at += 1;
                continue;
            };
            // Moving files is writing them: a scan that keeps the files leaves the save for a scan that writes, but holds one that scan would hold, since reading the moved file ends what makes it an old buffer.
            if mode == Files::Keep {
                let reason = match self.stale_save_refusal(bound) {
                    Some(reason) => {
                        state::set_stale_wait(
                            &*self.core.conn()?,
                            &file.key,
                            &state::StaleWait {
                                hash: file.hash.clone(),
                                reason: reason.clone(),
                            },
                        )?;
                        reason
                    }
                    None => format!(
                        "it is an old copy of {}, which a push that writes files takes",
                        bound.path
                    ),
                };
                waiting.insert(file.key.clone(), reason);
                at += 1;
                continue;
            }
            let replaced = snapshot
                .iter()
                .find(|row| row.path == file.key && row.item_id != bound.item_id);
            let hold = |reason: &String| {
                state::set_stale_wait(
                    &*self.core.conn()?,
                    &file.key,
                    &state::StaleWait {
                        hash: file.hash.clone(),
                        reason: reason.clone(),
                    },
                )
            };
            if let Some(reason) = self.stale_save_refusal(bound) {
                for item_id in self.wanting_held_path(snapshot, &file.key, &bound.item_id)? {
                    self.give_file_beside(&item_id, &file.key)?;
                }
                hold(&reason)?;
                waiting.insert(file.key.clone(), reason);
                at += 1;
                continue;
            }
            if let Some(replaced) = replaced {
                Self::unbind_item_at(&*self.core.conn()?, &replaced.path, &replaced.item_id)?;
            }
            match self.take_stale_save(file, bound)? {
                Err(reason) => {
                    for item_id in self.wanting_held_path(snapshot, &file.key, &bound.item_id)? {
                        self.give_file_beside(&item_id, &file.key)?;
                    }
                    hold(&reason)?;
                    waiting.insert(file.key.clone(), reason);
                    at += 1;
                }
                Ok(()) => {
                    let path = bound.path.clone();
                    seen.insert(path.clone());
                    let mut file = files.remove(at);
                    file.path = self.root.join(&path);
                    file.key = path;
                    file.folded = true;
                    match files.iter().position(|other| other.key == file.key) {
                        Some(other) => files[other] = file,
                        None => files.insert(at, file),
                    }
                }
            }
        }
        Ok(waiting)
    }

    // Bindings, by place in `snapshot`, whose file is gone and at whose path the volume finds an unbound file of `keys`: of several, one that is not held, then the one bound last. A bound file renamed there is followed by its identity instead.
    pub(super) fn respelled(
        &self,
        snapshot: &[state::Bound],
        seen: &HashSet<String>,
        keys: &[String],
        walked: &Walked,
    ) -> Result<Vec<(usize, String)>> {
        let mut missing: HashMap<String, Vec<usize>> = HashMap::new();
        for (at, row) in snapshot.iter().enumerate() {
            if !seen.contains(&row.path) {
                let name = marfa_rules::names::folded(&row.path);
                missing.entry(name).or_default().push(at);
            }
        }
        if missing.is_empty() {
            return Ok(Vec::new());
        }
        let bound: HashSet<&str> = snapshot.iter().map(|row| row.path.as_str()).collect();
        let known: HashSet<&str> = snapshot
            .iter()
            .filter_map(|row| row.identity.as_deref())
            .collect();
        let own = |key: &str| {
            walked
                .opened
                .get(&self.root.join(key))
                .and_then(|captured| identity::of(&captured.metadata.borrow()))
                .is_some_and(|found| known.contains(found.key().as_str()))
        };
        let mut respelled = Vec::new();
        for key in keys.iter().filter(|key| !bound.contains(key.as_str())) {
            let Some(rows) = missing.get(&marfa_rules::names::folded(key)) else {
                continue;
            };
            let mut rows: Vec<usize> = rows
                .iter()
                .copied()
                .filter(|at| self.one_name_on_volume(&snapshot[*at].path, key))
                .collect();
            if rows.len() > 1 {
                let conn = self.core.conn()?;
                let mut ranked = Vec::new();
                for at in rows {
                    let row = &snapshot[at];
                    let held = state::journaled_at(&conn, &row.path, &row.item_id)?
                        .is_some_and(|row| row.held());
                    let seen = state::seen_at(&conn, &row.path)?;
                    ranked.push((held, std::cmp::Reverse(seen), at));
                }
                ranked.sort();
                rows = ranked.into_iter().map(|(.., at)| at).collect();
            }
            if let Some(at) = rows.first()
                && !own(key)
            {
                respelled.push((*at, key.clone()));
            }
        }
        Ok(respelled)
    }

    fn one_name_on_volume(&self, moved: &str, key: &str) -> bool {
        moved == key
            || (marfa_rules::names::same(moved, key)
                && matches!(
                    (
                        self.root_dir.entry_identity(Path::new(moved)),
                        self.root_dir.entry_identity(Path::new(key)),
                    ),
                    (Ok(one), Ok(other)) if one == other
                ))
    }

    fn stale_save_refusal(&self, bound: &state::Bound) -> Option<String> {
        let own = |reason: &str| Some(format!("it is an old copy of {}, {reason}", bound.path));
        if bound.held.is_some() || bound.holds_refusal() {
            return own("which holds a change of its own; keep one of the two");
        }
        match self.read(self.root.join(&bound.path)) {
            Ok(found) if !bound.took(&state::hash(&found)) => {
                own("which holds an edit of its own; keep one of the two")
            }
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                own(&format!("which could not be replaced: {error}"))
            }
            _ => None,
        }
    }

    /// Every step is a rename that replaces nothing: the bound file aside, checked, the save in its place, then the aside removed.
    fn take_stale_save(
        &self,
        file: &Scanned,
        bound: &state::Bound,
    ) -> Result<std::result::Result<(), String>> {
        let own = |reason: &str| Err(format!("it is an old copy of {}, {reason}", bound.path));
        if bound.held.is_some() || bound.holds_refusal() {
            return Ok(own("which holds a change of its own; keep one of the two"));
        }
        let target = self.root.join(&bound.path);
        let edited = || own("which holds an edit of its own; keep one of the two");
        let failed = |error: std::io::Error| own(&format!("which could not be replaced: {error}"));
        let (from_dir, from_name) = match self.location(&file.path, false) {
            Ok(found) => found,
            Err(error) => return Ok(failed(error)),
        };
        let conn = self.core.conn()?;
        let place = match self
            .inside(target.parent())
            .and_then(|()| self.guarded(&conn, &target, true))
        {
            Ok(place) => place,
            Err(error) => return Ok(failed(error)),
        };
        let to_name = Path::new(&place.name);
        let place_save =
            || landing::rename_new_at(&from_dir, Path::new(&from_name), &place.directory, to_name);
        let withdrawn = landing::withdraw_at(
            &place.directory,
            place.guard(),
            to_name,
            |found| bound.took(&state::hash(found)),
            place_save,
        );
        Ok(match withdrawn {
            Ok(landing::Withdrawal::Absent) => match place_save() {
                Ok(()) => Ok(()),
                Err(error) => failed(error),
            },
            Ok(landing::Withdrawal::Removed) => Ok(()),
            Ok(landing::Withdrawal::Kept(None)) => edited(),
            Ok(landing::Withdrawal::Kept(Some(kept))) => own(&format!(
                "which was saved meanwhile while another file took its name; that save is kept as {}",
                super::joined(
                    &Path::new(&bound.path)
                        .parent()
                        .map(|parent| parent.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    &kept.to_string_lossy()
                )
            )),
            Ok(landing::Withdrawal::Undone(error)) => failed(error),
            Err(landing::RemoveError::Read(error) | landing::RemoveError::Remove(error)) => {
                failed(error)
            }
        })
    }

    /// Held ids decide first; then the binding by identity across every file before any by path, so a path never takes an item another file is by identity.
    fn claim(
        &self,
        scan: &ScanState,
        peers: &Peers<'_>,
        undecided: &HashMap<String, Undecided>,
    ) -> Result<(Vec<Option<Claim>>, Waiting, Vec<state::Bound>)> {
        let (files, snapshot, shown) = (&scan.files, &scan.snapshot, &scan.shown);
        let (settings, catalog) = (&scan.settings, &scan.catalog);
        let carried: Vec<state::Bound> = scan
            .records
            .iter()
            .map(|record| record.at(record.carrier()))
            .collect();
        let left: HashMap<&str, &str> = scan
            .records
            .iter()
            .map(|record| (record.item_id(), record.left()))
            .collect();
        let claimed = |item_id: &str, bound: Option<&state::Bound>| Claim {
            left: left.get(item_id).map(|left| left.to_string()),
            ..Claim::of(item_id, bound.cloned())
        };
        let by_mark: HashMap<&str, &state::Bound> = snapshot
            .iter()
            .chain(&carried)
            .filter_map(|row| row.identity.as_deref().map(|mark| (mark, row)))
            .collect();
        let released = Self::released(scan, |mark| by_mark.contains_key(mark));
        let by_path: HashMap<&str, &state::Bound> = snapshot
            .iter()
            .filter(|row| {
                undecided
                    .get(&row.path)
                    .is_none_or(|undecided| !undecided.carried)
            })
            .chain(&released)
            .map(|row| (row.path.as_str(), row))
            .collect();
        let by_item: HashMap<&str, &state::Bound> = snapshot
            .iter()
            .chain(&carried)
            .map(|row| (row.item_id.as_str(), row))
            .collect();
        let has_own_file = |row: &state::Bound, here: &str| {
            files.iter().any(|other| {
                other.key != here
                    && (other.id.as_deref() == Some(row.item_id.as_str())
                        || (row.identity.is_some()
                            && other.mark == row.identity
                            && other.id.as_deref().is_none_or(|id| id == row.item_id)))
            })
        };
        let members = OnceCell::new();
        // The item `id` is bound here and another file of this scan is at its path or carries its ID or identity.
        let present = |id: &str, here: &str| {
            by_item.get(id).is_some_and(|row| {
                files.iter().any(|other| {
                    other.key != here
                        && (other.key == row.path
                            || other.id.as_deref() == Some(id)
                            || row.identity.is_some() && other.mark == row.identity)
                })
            })
        };
        // folder-files/id-line-names-other-note: the note bound at the file's path took a new file, or the file at `id`'s path carries that note's ID.
        let traded = |file: &Scanned, id: &str| {
            by_path.get(file.key.as_str()).is_some_and(|other| {
                other.identity.is_some() && other.identity != file.mark
                    || by_item.get(id).is_some_and(|row| {
                        files.iter().any(|at| {
                            at.key == row.path && at.id.as_deref() == Some(other.item_id.as_str())
                        })
                    })
            })
        };
        // folder-files/id-line-names-other-note: the items bound at the file's path or identity that it is no file of.
        let aside: Vec<Vec<&state::Bound>> = files
            .iter()
            .map(|file| -> Result<Vec<&state::Bound>> {
                let Some(id) = file.id.as_deref() else {
                    return Ok(Vec::new());
                };
                let here: Vec<&state::Bound> = by_path
                    .get(file.key.as_str())
                    .into_iter()
                    .chain(file.mark.as_deref().and_then(|mark| by_mark.get(mark)))
                    .copied()
                    .collect();
                if here.iter().any(|bound| bound.item_id == id)
                    || present(id, &file.key)
                        && traded(file, id)
                        && !by_item
                            .get(id)
                            .is_some_and(|row| has_own_file(row, &file.key))
                {
                    return Ok(Vec::new());
                }
                let mut bound: Vec<&state::Bound> = Vec::new();
                for candidate in here {
                    if !candidate.bases.still_names(id)
                        && self
                            .core
                            .get(&candidate.item_id)?
                            .is_some_and(|item| item.version > 0)
                    {
                        bound.push(candidate);
                    }
                }
                bound.dedup_by(|a, b| a.item_id == b.item_id);
                Ok(bound)
            })
            .collect::<Result<_>>()?;
        let refuses = |at: usize, bound: &state::Bound| {
            aside[at].iter().any(|other| other.item_id == bound.item_id)
        };
        let outside = |id: &str| {
            self.core.conn().map_or(true, |conn| {
                crate::store::in_bin(&conn, id).unwrap_or(true)
                    || !crate::store::item_held(&conn, id).unwrap_or(false)
            }) || !self.holds(id, settings, &members)
        };
        let named = |at: usize| -> Option<&state::Bound> {
            let file = &files[at];
            file.mark
                .as_deref()
                .and_then(|mark| by_mark.get(mark))
                .or_else(|| by_path.get(file.key.as_str()))
                .copied()
                .filter(|bound| !refuses(at, bound))
        };

        // folder-files/unproven-copy-bound: a file bound to a copy still names the original until a pull writes the copy's ID.
        let kept_by_path = |file: &Scanned, id: &str| {
            by_path.get(file.key.as_str()).is_some_and(|bound| {
                bound.item_id != id
                    && (bound.identity == file.mark && present(id, &file.key)
                        || bound.bases.still_names(id))
            }) || file
                .mark
                .as_deref()
                .and_then(|mark| by_mark.get(mark))
                .is_some_and(|bound| bound.item_id != id && bound.bases.still_names(id))
        };
        let arriving = |at: usize, id: &str| {
            !kept_by_path(&files[at], id) && named(at).is_none_or(|bound| bound.item_id != id)
        };
        // folder-files/id-line-names-other-note: a file set aside from the item bound at it is never read from the server.
        let unheld = self.read_arrivals(
            files,
            &files
                .iter()
                .enumerate()
                .filter_map(|(at, file)| {
                    file.id
                        .as_deref()
                        .filter(|id| aside[at].is_empty() && arriving(at, id))
                        .map(|id| (at, id))
                })
                .collect::<Vec<_>>(),
            peers,
        )?;

        let mut contests: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        let mut waiting = Waiting::new();
        for (at, file) in files.iter().enumerate() {
            let Some(id) = file.id.as_deref() else {
                continue;
            };
            if kept_by_path(file, id)
                || !aside[at].is_empty() && (present(id, &file.key) || outside(id))
            {
                continue;
            }
            if arriving(at, id) {
                match self.arrival(id, settings, peers, &members, &unheld) {
                    Arrival::Copy => continue,
                    Arrival::Waits(reason) => {
                        waiting.insert(at, reason);
                        continue;
                    }
                    Arrival::Here => {}
                }
            }
            if self
                .core
                .get(id)?
                .is_some_and(|item| named_by_its_file(&item, catalog))
            {
                contests.entry(id).or_default().push(at);
            }
        }
        for (at, file) in files.iter().enumerate() {
            if file
                .id
                .as_deref()
                .is_some_and(|id| contests.contains_key(id))
            {
                continue;
            }
            if let Some(bound) = named(at)
                && let Some(members) = contests.get_mut(bound.item_id.as_str())
            {
                members.push(at);
            }
        }

        let mut claims: Vec<Option<Claim>> = vec![None; files.len()];
        let mut taken: HashSet<String> = HashSet::new();
        for (id, members) in &contests {
            let bound = by_item.get(id).copied();
            let keeper = bound
                .and_then(|bound| {
                    members
                        .iter()
                        .find(|at| bound.identity.is_some() && files[**at].mark == bound.identity)
                        .or_else(|| members.iter().find(|at| files[**at].key == bound.path))
                })
                .or_else(|| {
                    members.iter().min_by(|a, b| {
                        let (a, b) = (&files[**a], &files[**b]);
                        (a.born.is_none(), a.born, &a.key).cmp(&(b.born.is_none(), b.born, &b.key))
                    })
                });
            if let Some(at) = keeper {
                claims[*at] = Some(claimed(id, bound));
                taken.insert((*id).to_string());
            }
        }
        for (at, file) in files.iter().enumerate() {
            if claims[at].is_some() {
                continue;
            }
            if let Some(bound) = file.mark.as_deref().and_then(|mark| by_mark.get(mark))
                && !refuses(at, bound)
                && taken.insert(bound.item_id.clone())
            {
                claims[at] = Some(claimed(&bound.item_id, Some(bound)));
            }
        }
        for (at, file) in files.iter().enumerate() {
            if claims[at].is_some() || waiting.contains_key(&at) {
                continue;
            }
            if let Some(bound) = by_path.get(file.key.as_str())
                && !refuses(at, bound)
                && taken.insert(bound.item_id.clone())
            {
                claims[at] = Some(Claim::of(&bound.item_id, Some((*bound).clone())));
            }
        }
        for (at, file) in files.iter().enumerate() {
            if let Some(undecided) = undecided.get(&file.key)
                && !taken.contains(&undecided.item_id)
            {
                claims[at] = None;
                waiting
                    .entry(at)
                    .or_insert_with(|| undecided.reason.clone());
            }
        }
        let mut placed: Option<HashMap<String, Vec<crate::model::Edge>>> = None;
        let mut embedders: Option<HashMap<String, HashSet<String>>> = None;
        let mut unread: HashMap<String, String> = HashMap::new();
        for (at, file) in files.iter().enumerate() {
            if file.deferred
                || claims[at].is_some()
                || waiting.contains_key(&at)
                || file.id.is_some()
            {
                continue;
            }
            let placed = match &mut placed {
                Some(placed) => placed,
                None => {
                    unread = self.hold_attachments(
                        members.get_or_init(|| self.members(settings).unwrap_or_default()),
                    )?;
                    placed.insert(self.placed_here()?)
                }
            };
            let candidates = placed
                .get(&marfa_rules::names::folded(&file.key))
                .map(Vec::as_slice)
                .unwrap_or_default();
            for edge in candidates {
                if by_item.contains_key(edge.from_id.as_str()) || taken.contains(&edge.from_id) {
                    continue;
                }
                if !self.holds(&edge.from_id, settings, &members) {
                    let embedders =
                        embedders.get_or_insert_with(|| embedded_by(files, &claims, shown));
                    let Some(hosts) = embedders.get(&marfa_rules::names::folded(&file.key)) else {
                        continue;
                    };
                    let attached = self.core.edges_from(&edge.from_id)?.iter().any(|to| {
                        to.edge_type == embeds::ATTACHMENT_EDGE
                            && hosts.contains(&to.to_id)
                            && self.holds(&to.to_id, settings, &members)
                    });
                    if !attached {
                        continue;
                    }
                }
                let Some(item) = self.core.get(&edge.from_id)? else {
                    continue;
                };
                if carries_frontmatter(&file.path) && bytes_of(&item, catalog).is_none() {
                    continue;
                }
                // folder-files/identity-placement-different: judged against the item, never a new item.
                if !self.holds_bytes(&item, file, catalog) {
                    taken.insert(item.id.clone());
                    claims[at] = Some(Claim {
                        left: None,
                        item_id: item.id.clone(),
                        bound: Some(state::Bound {
                            path: file.key.clone(),
                            item_id: item.id,
                            identity: None,
                            volume: file.volume.clone(),
                            content_hash: file.hash.clone(),
                            presentation: None,
                            blob: None,
                            written_hash: None,
                            links: Vec::new(),
                            embeds: Vec::new(),
                            lines: Vec::new(),
                            edit_line: None,
                            held: Some(Hold::BaseUnproven),
                            writes: state::Writes::default(),
                            bases: super::bases::Bases::fresh(),
                        }),
                    });
                    break;
                }
                taken.insert(item.id.clone());
                let blob = bytes_of(&item, catalog).map(str::to_string);
                let runs = file.executable.filter(|_| blob.is_some());
                let held = super::bases::Generation {
                    read_back: true,
                    bytes: Some(file.hash.clone()),
                    ..super::bases::Generation::written(
                        item.version,
                        super::bases::print_at(&*self.core.conn()?, &item.id, item.version)?,
                        carries_frontmatter(&file.path).then_some(item.version),
                    )
                };
                claims[at] = Some(Claim {
                    left: None,
                    item_id: item.id.clone(),
                    bound: Some(state::Bound {
                        path: file.key.clone(),
                        item_id: item.id,
                        identity: None,
                        volume: file.volume.clone(),
                        content_hash: file.hash.clone(),
                        presentation: None,
                        blob,
                        written_hash: Some(file.hash.clone()),
                        links: Vec::new(),
                        embeds: Vec::new(),
                        lines: Vec::new(),
                        edit_line: None,
                        held: None,
                        writes: state::Writes::default(),
                        bases: super::bases::Bases {
                            executable: runs,
                            ..super::bases::Bases::of(held)
                        },
                    }),
                });
                break;
            }
            // Neither new nor that item until it can be read: a pull would write that item's file beside the new one's.
            if claims[at].is_none() && !unread.is_empty() {
                let embedders = embedders.get_or_insert_with(|| embedded_by(files, &claims, shown));
                for host in embedders
                    .get(&marfa_rules::names::folded(&file.key))
                    .into_iter()
                    .flatten()
                {
                    if !self.holds(host, settings, &members) {
                        continue;
                    }
                    let edges = self.core.edges_to(host)?;
                    let Some(error) = edges
                        .iter()
                        .filter(|edge| edge.edge_type == embeds::ATTACHMENT_EDGE)
                        .find_map(|edge| unread.get(&edge.from_id))
                    else {
                        continue;
                    };
                    waiting.insert(
                        at,
                        format!(
                            "a document here embeds it and has an attached file that cannot be read yet ({error}), which may be this file's item; it is taken once that file can be read"
                        ),
                    );
                    break;
                }
            }
        }
        for (at, file) in files.iter().enumerate() {
            if file.deferred
                || claims[at].is_some()
                || waiting.contains_key(&at)
                || file.id.is_some()
            {
                continue;
            }
            let Some(theirs) = peers.left_behind(
                file.mark.as_deref(),
                &file.hash,
                carries_frontmatter(&file.path),
            ) else {
                continue;
            };
            if by_item.contains_key(theirs.item_id.as_str()) || taken.contains(&theirs.item_id) {
                continue;
            }
            match self.read_unheld(&theirs.item_id)? {
                Some(reason) => {
                    waiting.insert(at, reason);
                }
                None if self.core.get(&theirs.item_id)?.is_some() => {
                    let writes = match self.take_over(&theirs) {
                        Err(error) if removal_holds(&error) => {
                            waiting.insert(at, error.to_string());
                            continue;
                        }
                        writes => writes?,
                    };
                    taken.insert(theirs.item_id.clone());
                    claims[at] = Some(Claim {
                        left: None,
                        item_id: theirs.item_id.clone(),
                        bound: Some(state::Bound {
                            edit_line: None,
                            held: theirs.held.clone().filter(|_| theirs.unproven()),
                            writes,
                            ..theirs
                        }),
                    });
                }
                None => {}
            }
        }
        let mut replaced: Vec<state::Bound> = Vec::new();
        for (at, ((file, claim), aside)) in files.iter().zip(&claims).zip(&aside).enumerate() {
            if undecided.contains_key(&file.key) && waiting.contains_key(&at) {
                continue;
            }
            // folder-files/unproven-copy-moved-over: the item a moved copy replaced keeps its path; folder-files/replaced-file-written-again: one a held file replaced waits for its judging.
            if claim.as_ref().is_some_and(|claim| {
                file.id.as_deref() != Some(claim.item_id.as_str())
                    || claim.bound.is_none()
                    || peers
                        .copy_moved(
                            file.recorded_mark().as_deref(),
                            &claim.item_id,
                            &self.folder,
                        )
                        .is_some()
            }) {
                continue;
            }
            for bound in aside {
                if !replaced.iter().any(|kept| kept.item_id == bound.item_id) {
                    replaced.push((*bound).clone());
                }
            }
        }
        Ok((claims, waiting, replaced))
    }

    // folder-files/moved-unsent-change: queues the requests that wait where the file was, and gives what its binding here keeps.
    fn take_over(&self, theirs: &state::Bound) -> Result<state::Writes> {
        let left = &theirs.writes;
        let held = match left.repeats.as_slice() {
            [] => HashSet::new(),
            repeats => {
                let cache = self.core.cache()?;
                // Until the uploads are queued, only this keeps their bytes from a trim.
                let _held = cache.hold();
                let uploads = repeats.iter().filter_map(|repeat| repeat.upload.as_ref());
                let opened: std::io::Result<Vec<_>> = uploads
                    .filter_map(|(_, at)| at.as_ref())
                    .map(|at| Ok((at, std::fs::File::open(at)?)))
                    .collect();
                // Let go of there since: the change stays with that folder.
                match opened {
                    Err(_) => HashSet::new(),
                    Ok(opened) => {
                        for (at, bytes) in opened {
                            cache.took(&cache.take_reader(at, bytes)?, true);
                        }
                        self.core.queueing(|tx| {
                            let record = shown::shown(tx, &theirs.item_id)?.unwrap_or_default();
                            if left.tags.is_some() && record.tags.is_none() {
                                let tags = left.tags.clone();
                                shown::keep(tx, &theirs.item_id, &shown::Shown { tags, ..record })?;
                            }
                            crate::store::queue_repeats(tx, repeats)
                        })?
                    }
                }
            }
        };
        let mut writes = state::Writes {
            save: left.save,
            queued: left.queued.clone(),
            linked: left.linked.clone(),
            misread: left.misread,
            ..state::Writes::default()
        };
        if theirs.content_hash == state::UNTAKEN {
            let edits = left.refused.iter();
            let edits = edits.filter(|refused| refused.change == state::Change::Edit);
            writes.refused = edits.cloned().collect();
        }
        writes.queued.retain(|write| held.contains(&write.id));
        writes.linked.retain(|id| held.contains(id));
        Ok(writes)
    }

    // With its carrying file gone, a file that names no item where a carried item was bound is that item's, saved anew.
    fn released(scan: &ScanState, known: impl Fn(&str) -> bool) -> Vec<state::Bound> {
        let same = marfa_rules::names::same;
        let latest = |record: &state::Carried| {
            scan.records.iter().all(|other| {
                !same(&other.home, &record.home)
                    || (&other.since, other.item_id()) <= (&record.since, record.item_id())
            })
        };
        scan.records
            .iter()
            .filter(|record| {
                scan.gone.contains(record.item_id())
                    && latest(record)
                    && !scan
                        .snapshot
                        .iter()
                        .any(|row| same(&row.path, &record.home))
            })
            .filter_map(|record| {
                let file = scan
                    .files
                    .iter()
                    .find(|file| same(&file.key, &record.home))?;
                (file.id.is_none()
                    && !file.deferred
                    && file.unreadable.is_none()
                    && !scan.stale.contains_key(&file.key)
                    && !file.mark.as_deref().is_some_and(&known))
                .then(|| record.at(&file.key))
            })
            .collect()
    }

    fn follow_unread(
        &self,
        file: &Scanned,
        claim: Option<Claim>,
        catalog: &Catalog,
        withheld: &placement::Withheld,
        report: &mut ScanReport,
    ) -> Result<()> {
        let Some(claim) = claim else {
            return Ok(());
        };
        let Some(bound) = claim.leaving() else {
            return Ok(());
        };
        let mut writes = bound.writes.clone();
        if bound.path != file.key && bound.unproven() {
            return self.follow_unproven(&bound, file);
        }
        if bound.path != file.key {
            self.keep_renamed(&bound, file)?;
            self.core.refuse_removing(&bound.item_id)?;
            state::note_left(
                &*self.core.conn()?,
                &self.folder,
                &bound.item_id,
                &bound.path,
            )?;
            let shown = bound
                .presentation
                .as_ref()
                .and_then(|agreed| line_of(agreed.front()));
            self.place(&bound.item_id, &file.key, withheld)?;
            if let Some(retitle) =
                self.renamed_title(&bound.item_id, &bound, file, None, catalog)?
                && retitle.refusal(&retitle.title, catalog).is_none()
                && let Some(id) =
                    self.queue_title(&bound.item_id, &retitle, &retitle.title, shown)?
            {
                writes.queued.push(state::Queued {
                    id,
                    save: writes.save,
                    line: None,
                    default: false,
                });
            }
            report.renamed += 1;
        }
        let recorded = file.recorded_mark();
        if bound.path != file.key || bound.identity != recorded || claim.left.is_some() {
            let conn = self.core.conn()?;
            let item_id = bound.item_id.clone();
            state::bind(
                &conn,
                &state::Bound {
                    path: file.key.clone(),
                    identity: recorded,
                    writes,
                    ..bound
                },
            )?;
            state::journal_clear(&conn, &file.key, &item_id)?;
        }
        Ok(())
    }

    fn size_warning(
        &self,
        file: &Scanned,
        item_id: &str,
        catalog: &Catalog,
    ) -> Result<Option<Flagged>> {
        Ok(if self.file_item(item_id, catalog)? {
            None
        } else {
            near_limit(&file.key, &file.text, catalog.request_limit())
        })
    }

    fn holds_bytes(&self, item: &Item, file: &Scanned, catalog: &Catalog) -> bool {
        if marfa_rules::folder::is_hidden(&item.r#type) || !suited(item, &file.key, catalog) {
            return false;
        }
        match bytes_of(item, catalog) {
            Some(blob) => crate::blob::named(blob).is_ok_and(|named| {
                file.source
                    .as_ref()
                    .is_some_and(|bytes| crate::blob::name_of(bytes) == named)
            }),
            None => {
                file.unreadable.is_none()
                    && state::hash(
                        item.properties
                            .get(fields::body_field(catalog, &item.r#type))
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .as_bytes(),
                    ) == file.hash
            }
        }
    }

    fn arrival(
        &self,
        id: &str,
        settings: &Settings,
        peers: &Peers<'_>,
        members: &OnceCell<HashSet<String>>,
        unheld: &HashMap<String, Option<String>>,
    ) -> Arrival {
        match peers.carry(id) {
            Ok(true) if self.holds(id, settings, members) => return Arrival::Here,
            Ok(true) => return Arrival::Copy,
            Err(unsure) if !self.holds(id, settings, members) => {
                return Arrival::Waits(unsure.reason);
            }
            _ => {}
        }
        match unheld.get(id) {
            Some(Some(reason)) => Arrival::Waits(reason.clone()),
            _ => Arrival::Here,
        }
    }

    /// folder-files/narrowed-arrival-read, folder-files/narrowed-arrival-read-batched, folder-files/narrowed-arrival-read-once
    fn read_arrivals(
        &self,
        files: &[Scanned],
        arriving: &[(usize, &str)],
        peers: &Peers<'_>,
    ) -> Result<HashMap<String, Option<String>>> {
        let (narrowed, known) = {
            let conn = self.core.conn()?;
            (
                crate::store::slice_query(&conn)?.is_some(),
                state::unheld(&conn)?,
            )
        };
        let mut answers: HashMap<String, Option<String>> = HashMap::new();
        let mut remembered: HashMap<&str, (&str, &str)> = HashMap::new();
        let mut asks: Vec<(&Scanned, &str)> = Vec::new();
        let mut wanted: Vec<String> = Vec::new();
        for &(at, id) in arriving {
            let file = &files[at];
            // folder-files/narrowed-arrival-malformed-id
            if !marfa_rules::validation::is_id(id) || peers.carry(id) != Ok(false) {
                continue;
            }
            // Peers read this copy's store as they load, so its lock is let go before they are asked.
            let held = crate::store::item_held(&*self.core.conn()?, id)?;
            if held {
                continue;
            }
            if !narrowed {
                match peers.held_elsewhere(id) {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(unsure) => {
                        answers.insert(id.to_string(), Some(unsure.reason));
                        continue;
                    }
                }
            }
            if known
                .get(&file.key)
                .is_some_and(|(known_id, hash)| known_id == id && *hash == file.hash)
            {
                remembered.insert(&file.key, (id, &file.hash));
                answers.entry(id.to_string()).or_insert(None);
                continue;
            }
            asks.push((file, id));
            if !answers.contains_key(id) {
                answers.insert(id.to_string(), None);
                wanted.push(id.to_string());
            }
        }
        let mut not_shown: HashSet<String> = HashSet::new();
        for (id, answer) in self.core.pin_many(&wanted) {
            if matches!(answer, Ok(false)) {
                not_shown.insert(id.clone());
            }
            answers.insert(id, unheld_waits(answer));
        }
        for (file, id) in asks {
            if not_shown.contains(id) {
                remembered.insert(&file.key, (id, &file.hash));
            }
        }
        let read: Vec<&str> = files
            .iter()
            .filter(|file| !file.deferred)
            .map(|file| file.key.as_str())
            .collect();
        state::set_unheld(&*self.core.conn()?, &known, &read, &remembered)?;
        Ok(answers)
    }

    fn holds(&self, id: &str, settings: &Settings, members: &OnceCell<HashSet<String>>) -> bool {
        members
            .get_or_init(|| self.members(settings).unwrap_or_default())
            .contains(id)
    }

    fn read_unheld(&self, id: &str) -> Result<Option<String>> {
        if crate::store::item_held(&*self.core.conn()?, id)? {
            return Ok(None);
        }
        Ok(self
            .core
            .pin_many(&[id.to_string()])
            .pop()
            .and_then(|(_, answer)| unheld_waits(answer)))
    }

    fn hold_additions(
        &self,
        scan: &mut ScanState,
        claims: &[Option<Claim>],
        waiting: &Waiting,
        outside: &HashSet<usize>,
    ) -> Result<HashSet<usize>> {
        let conn = self.core.conn()?;
        let confirmed = state::additions_allowed(&conn)?;
        let every = self.every_addition.swap(false, Ordering::AcqRel);
        let first_scan = !state::additions_gated(&conn)?;
        let waited: Vec<&String> = scan
            .files
            .iter()
            .enumerate()
            .filter(|(at, file)| {
                claims[*at].is_none()
                    && (waiting.contains_key(at) || file.deferred || file.unreadable.is_some())
            })
            .map(|(_, file)| &file.key)
            .collect();
        // A file this pass does not judge keeps what would have let it in, and a pause that held it back.
        let mut kept: Vec<String> = waited
            .iter()
            .filter(|path| every || first_scan || confirmed.contains(path))
            .map(|path| (*path).clone())
            .collect();
        kept.sort();
        state::set_additions_allowed(&conn, &kept)?;
        let still_paused: Vec<String> = state::paused_additions(&conn)?
            .into_iter()
            .filter(|path| waited.contains(&path) && !kept.contains(path))
            .collect();
        if first_scan && !super::first::waiting(&conn)? {
            state::gate_additions(&conn)?;
        }
        drop(conn);
        let new: Vec<usize> = self
            .new_files(scan, claims, waiting)
            .into_iter()
            .filter(|at| !outside.contains(at))
            .filter(|at| self.would_send(&scan.files[*at], scan))
            .collect();
        let conn = self.core.conn()?;
        let counted: Vec<usize> = new
            .iter()
            .copied()
            .filter(|at| !every && !confirmed.contains(&scan.files[*at].key))
            .collect();
        let now_ms = crate::store::millis_at(crate::clock::system_time());
        let mut sent = state::additions_sent(&conn)?;
        let lately = state::within_window(&mut sent, now_ms);
        let mut held = HashSet::new();
        let mut paths = Vec::new();
        if !first_scan && !counted.is_empty() {
            let standing = !still_paused.is_empty() || {
                let held = state::paused_additions(&conn)?;
                counted.iter().any(|at| held.contains(&scan.files[*at].key))
            };
            if !standing {
                state::clear_paused_base(&conn)?;
            }
            let base = if standing {
                state::paused_base(&conn)?
            } else {
                lately
            };
            let exceeded = scan.settings.addition_threshold.exceeded(
                base + counted.len() + still_paused.len(),
                state::bound_count(&conn)?,
            );
            if exceeded {
                for at in &counted {
                    paths.push(scan.files[*at].key.clone());
                    held.insert(*at);
                }
                state::set_paused_base(&conn, base)?;
            } else {
                state::record_sent(&mut sent, now_ms, counted.len());
            }
        }
        state::set_additions_sent(&conn, &sent)?;
        paths.extend(still_paused);
        paths.sort();
        state::set_paused_additions(&conn, &paths)?;
        scan.report.paused_additions = held.len();
        Ok(held)
    }

    fn new_files(
        &self,
        scan: &ScanState,
        claims: &[Option<Claim>],
        waiting: &Waiting,
    ) -> Vec<usize> {
        scan.files
            .iter()
            .enumerate()
            .filter(|(at, file)| {
                claims[*at].is_none()
                    && !waiting.contains_key(at)
                    && !file.deferred
                    && file.unreadable.is_none()
                    && !(scan.only_embedded.contains(&file.key)
                        && !scan.embedded.contains(&file.key))
            })
            .map(|(at, _)| at)
            .collect()
    }

    fn hold_outside(
        &self,
        scan: &mut ScanState,
        claims: &[Option<Claim>],
        waiting: &Waiting,
    ) -> Result<HashSet<usize>> {
        let mut held = HashSet::new();
        let mut kept_back = HashSet::new();
        let mut paths = Vec::new();
        if scan.settings.outside_query == OutsideQuery::Hold {
            let pending = self.pending_beneath_of(&scan.settings)?;
            for at in self.new_files(scan, claims, waiting) {
                match self.is_outside(&scan.files[at], scan, &pending)? {
                    Some(false) => {}
                    Some(true) => {
                        paths.push(scan.files[at].key.clone());
                        held.insert(at);
                    }
                    None => {
                        kept_back.insert(at);
                    }
                }
            }
        }
        paths.sort();
        state::set_held_outside(&*self.core.conn()?, &paths)?;
        scan.report.held_outside = held.len();
        held.extend(kept_back);
        Ok(held)
    }

    fn is_outside(
        &self,
        file: &Scanned,
        scan: &ScanState,
        pending: &PendingBeneath,
    ) -> Result<Option<bool>> {
        let (catalog, edge_types) = (&scan.catalog, &scan.edge_types);
        let settings = match pending {
            PendingBeneath::Unbound(named) if named.as_deref() != Some(file.key.as_str()) => {
                return Ok(Some(true));
            }
            PendingBeneath::Bound(named) => &**named,
            _ => &scan.settings,
        };
        if let Some(file_type) = self.file_type_of(&file.path, settings, catalog) {
            let draft = file_item_draft(file, file_type, settings, catalog);
            let edges = default_edges_of(settings, None);
            return Ok(self.judge_outside(settings, catalog, &draft, ItemState::Active, &edges));
        }
        if scan.embedded.contains(&file.key) && bytes_type(&file.path, catalog).is_some() {
            return Ok(Some(false));
        }
        let document = file.document();
        let Ok(made) = new_document(&file.key, &document, (settings, catalog, edge_types)) else {
            return Ok(Some(false));
        };
        if admission_hold(catalog, &file.key, &made.draft).is_some() {
            return Ok(Some(false));
        }
        let state = made.read.lines.state.unwrap_or(ItemState::Active);
        let mut edges = default_edges_of(settings, Some((&document.front, edge_types)));
        let mut resolver = Resolver::new(&self.core, catalog, &BoundFiles, &crate::NEVER_STOPPED);
        match self.own_edges(&document.front, edge_types, catalog, &mut resolver) {
            Ok(own) => edges.extend(own),
            Err(error) if error.is_copy_wide() => return Err(error),
            Err(_) => return Ok(None),
        }
        Ok(self.judge_outside(settings, catalog, &made.draft, state, &edges))
    }

    fn judge_outside(
        &self,
        settings: &Settings,
        catalog: &Catalog,
        draft: &crate::model::Draft,
        made: ItemState,
        edges: &[(marfa_rules::catalog::End, String, String)],
    ) -> Option<bool> {
        self.core
            .would_be_held_by(
                settings,
                catalog,
                draft,
                made,
                edges,
                local_admission_refusal,
            )
            .ok()
            .map(|held| !held)
    }

    fn would_send(&self, file: &Scanned, scan: &ScanState) -> bool {
        let (settings, catalog, edge_types) = (&scan.settings, &scan.catalog, &scan.edge_types);
        let embedded = scan.embedded.contains(&file.key);
        let file_type = self
            .file_type_of(&file.path, settings, catalog)
            .or_else(|| embedded.then(|| bytes_type(&file.path, catalog)).flatten());
        if file_type.is_some() {
            return true;
        }
        match new_document(&file.key, &file.document(), (settings, catalog, edge_types)) {
            Ok(made) => admission_hold(catalog, &file.key, &made.draft).is_none(),
            Err(_) => false,
        }
    }

    fn hold_unreadable(
        &self,
        file: &Scanned,
        claim: Option<&Claim>,
        reason: &str,
        withheld: &placement::Withheld,
    ) -> Result<()> {
        let Some(bound) = &claim.and_then(Claim::leaving) else {
            return Ok(());
        };
        if bound.path != file.key {
            self.keep_renamed(bound, file)?;
            self.core.refuse_removing(&bound.item_id)?;
            self.place(&bound.item_id, &file.key, withheld)?;
        }
        let conn = self.core.conn()?;
        state::bind(
            &conn,
            &state::Bound {
                path: file.key.clone(),
                identity: file.recorded_mark(),
                content_hash: file.hash.clone(),
                written_hash: None,
                held: Some(Hold::unreadable(reason)),
                writes: state::Writes {
                    misread: false,
                    ..bound.writes.clone()
                },
                ..bound.clone()
            },
        )?;
        state::journal_clear(&conn, &file.key, &bound.item_id)
    }

    /// Binds the file at its new path and keeps the path it left, sending nothing until the hold ends.
    /// folder-files/unproven-held: a held file's move is followed, and its title and place are not sent.
    fn follow_unproven(&self, bound: &state::Bound, file: &Scanned) -> Result<()> {
        let mut conn = self.core.conn()?;
        let tx = conn.transaction()?;
        Self::unbind_item_at(&tx, &bound.path, &bound.item_id)?;
        state::bind(
            &tx,
            &state::Bound {
                path: file.key.clone(),
                identity: file.recorded_mark(),
                ..bound.clone()
            },
        )?;
        state::journal_clear(&tx, &file.key, &bound.item_id)?;
        tx.commit()?;
        Ok(())
    }

    fn keep_renamed(&self, bound: &state::Bound, file: &Scanned) -> Result<()> {
        self.keep_all_renamed(&[(bound, file)])
    }

    // Before any file is bound: a renamed file whose old path another file has would lose its record to that file's.
    fn keep_displaced(&self, files: &[Scanned], claims: &[Option<Claim>]) -> Result<()> {
        let standing: HashSet<&str> = files.iter().map(|file| file.key.as_str()).collect();
        let mut displaced = Vec::new();
        for (file, claim) in files.iter().zip(claims) {
            if let Some(Claim {
                item_id,
                bound: Some(bound),
                left: None,
            }) = claim
                && bound.path != file.key
                && standing.contains(bound.path.as_str())
                && !bound.unproven()
                && self.core.get(item_id)?.is_some()
            {
                displaced.push((bound, file));
            }
        }
        self.keep_all_renamed(&displaced)
    }

    /// Binds each file at its new path with the path it left, which the next scan reads as the rename.
    fn keep_all_renamed(&self, renamed: &[(&state::Bound, &Scanned)]) -> Result<()> {
        let mut conn = self.core.conn()?;
        let tx = conn.transaction()?;
        for (bound, file) in renamed {
            if bound.path != file.key {
                Self::unbind_item_at(&tx, &bound.path, &bound.item_id)?;
            }
        }
        for (bound, file) in renamed {
            let mut kept = (*bound).clone();
            kept.writes
                .renamed_from
                .get_or_insert_with(|| bound.path.clone());
            kept.path = file.key.clone();
            kept.identity = file.recorded_mark();
            state::bind(&tx, &kept)?;
            state::journal_clear(&tx, &file.key, &bound.item_id)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Reads a binding a hold kept at its new path as the rename once the hold ends; `Err` while it lasts.
    fn rename_held_back(
        &self,
        claim: Option<Claim>,
        path: &str,
    ) -> Result<std::result::Result<Option<Claim>, String>> {
        let Some(Claim {
            item_id,
            bound: Some(mut bound),
            left,
        }) = claim
        else {
            return Ok(Ok(claim));
        };
        if let Some(from) = bound.writes.renamed_from.clone()
            && !bound.unproven()
        {
            if let Err(error) = self.core.refuse_removing(&item_id) {
                return Ok(Err(error.to_string()));
            }
            if self.core.get(&item_id)?.is_some() {
                bound.writes.renamed_from = None;
                // Renamed back after its new placement was queued: a rename of its own, which sends the old one.
                let placed = placement::placed_path(self.placement(&item_id)?.as_ref());
                if from != path || placed.is_none_or(|placed| placed == from) {
                    bound.path = from;
                }
            }
        }
        Ok(Ok(Some(Claim {
            item_id,
            bound: Some(bound),
            left,
        })))
    }

    fn follow_refused_state(&self, mut bound: state::Bound, file: &Scanned) -> Result<()> {
        if bound.path == file.key
            && bound.identity == file.mark
            && bound.content_hash == file.hash
            && state::bound_at(&*self.core.conn()?, &file.key)?
                .is_some_and(|now| now.item_id == bound.item_id)
        {
            return Ok(());
        }
        let old_path = std::mem::replace(&mut bound.path, file.key.clone());
        bound.identity = file.mark.clone();
        bound.content_hash = file.hash.clone();
        bound.presentation = Some(file.document().presentation());
        bound.written_hash = None;
        let mut conn = self.core.conn()?;
        let tx = conn.transaction()?;
        state::bind(&tx, &bound)?;
        if old_path != file.key {
            Self::unbind_item_at(&tx, &old_path, &bound.item_id)?;
        }
        tx.commit()?;
        Ok(())
    }

    fn wanting_held_path(
        &self,
        snapshot: &[state::Bound],
        path: &str,
        saved: &str,
    ) -> Result<Vec<String>> {
        let mut wanting: Vec<String> = snapshot
            .iter()
            .filter(|row| row.path == path && row.item_id != saved)
            .map(|row| row.item_id.clone())
            .collect();
        if let Some(edges) = self.placed_here()?.get(&marfa_rules::names::folded(path)) {
            wanting.extend(
                edges
                    .iter()
                    .map(|edge| edge.from_id.clone())
                    .filter(|id| id != saved && !snapshot.iter().any(|row| &row.item_id == id)),
            );
        }
        wanting.dedup();
        Ok(wanting)
    }

    /// The item bound at `path` that a file naming `item_id` replaces there.
    pub(super) fn replaced_at(&self, path: &str, item_id: &str) -> Result<Option<String>> {
        Ok(state::bound_at(&*self.core.conn()?, path)?
            .filter(|bound| bound.item_id != item_id)
            .map(|bound| bound.item_id))
    }

    /// folder-files/replaced-file-written-again: the item a held file replaced gets a file beside once judging takes the file as its own item's, and keeps its path where judging made a conflicted copy. Answers whether it placed one.
    pub(super) fn give_judged_beside(&self) -> Result<bool> {
        let mut placed = false;
        let due = state::bound_giving_beside(&*self.core.conn()?)?;
        for bound in due {
            let Some(other) = bound.writes.beside.clone().filter(|_| bound.held.is_none()) else {
                continue;
            };
            landing::stop_if_asked(&self.root.join(&bound.path), "crash-judged-before-beside");
            let at_path = self.placement(&other)?.is_some_and(|edge| {
                placement::path_of(&edge)
                    .is_some_and(|path| placement::same_path(path, &bound.path))
            });
            if at_path && !state::item_in_folder(&*self.core.conn()?, &other)? {
                placed |= self.place_beside_file_at(&other, &bound.path)?;
            }
            let conn = self.core.conn()?;
            if let Some(mut now) = state::bound_at(&conn, &bound.path)?
                && now.item_id == bound.item_id
                && now.writes.beside.as_deref() == Some(other.as_str())
            {
                now.writes.beside = None;
                state::bind(&conn, &now)?;
            }
        }
        Ok(placed)
    }

    fn give_file_beside(&self, item_id: &str, path: &str) -> Result<()> {
        self.place_beside_file_at(item_id, path)?;
        landing::stop_if_asked(&self.root.join(path), "crash-replaced-note-between-steps");
        Self::unbind_item_at(&*self.core.conn()?, path, item_id)
    }

    fn place_beside_file_at(&self, item_id: &str, path: &str) -> Result<bool> {
        let placed = self.placed_here()?;
        let bound = state::bound_paths(&*self.core.conn()?)?;
        let lists = self.settings()?.lists()?;
        let taken = |candidate: &str| {
            !lists.takes(candidate)
                || placed
                    .get(&marfa_rules::names::folded(candidate))
                    .is_some_and(|edges| edges.iter().any(|edge| edge.from_id != item_id))
                || bound
                    .iter()
                    .any(|(held, _)| marfa_rules::names::same(held, candidate))
                || !self.writes_at(&lists, candidate)
                || self.exists(self.root.join(candidate))
        };
        // folder-files/replaced-file-none-free
        let Some(numbered) = placement::beside(path, taken) else {
            return Ok(false);
        };
        self.place(item_id, &numbered, &self.withheld()?)?;
        Ok(true)
    }

    pub(super) fn unbind_item_at(
        conn: &rusqlite::Connection,
        path: &str,
        item_id: &str,
    ) -> Result<()> {
        if state::bound_at(conn, path)?.is_some_and(|row| row.item_id == item_id) {
            state::unbind(conn, path)?;
            state::journal_clear(conn, path, item_id)?;
        }
        Ok(())
    }

    fn sweep_journal(&self, scan: &mut ScanState, peers: &Peers<'_>) -> Result<bool> {
        let (settings, full, report) = (&scan.settings, scan.full, &mut scan.report);
        let waits = |row: &state::Journaled| {
            scan.waits
                .contains(&(row.path.clone(), row.item_id.clone()))
        };
        let (journaled, left, standing, of) = {
            let conn = self.core.conn()?;
            (
                state::journaled(&conn)?,
                state::items_binned_or_gone_while_missing(&conn)?,
                state::unanswered(&conn, state::Removal::Disk)?,
                state::bound_count(&conn)?,
            )
        };
        let left = |row: &state::Journaled| left.contains(&row.item_id);
        let sweep = Sweep::default();
        // One that waits for its volume is not looked for below, and the watch would wake for it at once.
        let mut kept = journaled.iter().any(|row| waits(row) && row.looked_for());
        let (held, journaled): (Vec<state::Journaled>, Vec<state::Journaled>) =
            journaled.into_iter().partition(state::Journaled::held);
        // folder-guards/removal-pause-stands, folder-guards/removal-pause-joins
        let paused = {
            // folder-guards/removal-found-elsewhere
            let goes = |row: &&state::Journaled| !left(row) && !row.arriving();
            let missing: BTreeSet<&str> = journaled
                .iter()
                .filter(goes)
                .map(|row| row.path.as_str())
                .collect();
            let mut paths: BTreeSet<&str> = standing
                .iter()
                .map(String::as_str)
                .filter(|path| missing.contains(path))
                .collect();
            let removed = journaled
                .iter()
                .filter(goes)
                .filter(|row| !waits(row))
                .count();
            if !paths.is_empty() || settings.removal_threshold.exceeded(removed, of) {
                paths.extend(missing);
            }
            let paths: Vec<String> = paths.into_iter().map(str::to_string).collect();
            state::set_paused(&*self.core.conn()?, state::Removal::Disk, &paths)?;
            report.paused = paths.len();
            !paths.is_empty()
        };
        let letting = match (scan.scope.is_some(), paused) {
            (true, _) => Letting::Quick,
            (false, true) => Letting::Waiting,
            (false, false) => Letting::Sweep,
        };
        let (away, held): (Vec<state::Journaled>, Vec<state::Journaled>) =
            held.into_iter().partition(|row| row.away().is_some());
        let mut unread = Vec::new();
        for row in &away {
            // Only a full scan looks for it in the other folders.
            let moved = full
                && matches!(
                    self.let_go_missing(&row.path, &row.item_id, settings, peers, &sweep, letting)?,
                    Missing::Moved
                );
            if moved {
                report.moved_away += 1;
            } else if let Some(held) = row.away().filter(|held| held.said().is_some()) {
                report.unsure.push(Unsure::held(&row.path, held));
                unread.push(held);
            }
        }
        report.directories.extend(detached::directories(unread));
        let look = full || self.kept_look_due()?;
        if paused {
            self.note_kept_look_passed()?;
        }
        let now = crate::store::millis_at(crate::clock::system_time());
        let mut due = Vec::new();
        for row in held {
            let waits = waits(&row);
            let left = left(&row);
            let Some(state::Kept::Unsure(unsure)) = row.kept else {
                continue;
            };
            if !waits && (left || unsure.unanswered && look && !paused) {
                due.push((row.path, row.item_id));
            } else {
                report.unsure.push(Unsure::why(row.path, unsure.reason));
            }
        }
        for row in journaled {
            if waits(&row)
                || paused && !left(&row)
                || !elapsed_past(&row.missing_since, now, RENAME_GRACE)
                || row.arriving() && !look
            {
                continue;
            }
            due.push((row.path, row.item_id));
        }
        self.decide_changed(&due, settings, &sweep)?;
        for (path, item_id) in due {
            match self.let_go_missing(&path, &item_id, settings, peers, &sweep, letting)? {
                Missing::Unwalked => return Ok(false),
                Missing::Moved => report.moved_away += 1,
                Missing::Arriving => kept = true,
                Missing::Changed(_) => {}
                Missing::Unsure(reason) => {
                    kept = true;
                    report.unsure.push(Unsure::why(path, reason));
                }
                Missing::Deleted => {
                    report.deleted += 1;
                    report.trashed.push(path);
                    report.trashed_items.push(item_id);
                }
                Missing::Gone | Missing::Carried | Missing::BoundAt(_) => {}
            }
        }
        if kept && look {
            *self
                .kept_looked
                .lock()
                .map_err(|_| CoreError::Store("the kept look's record was poisoned".into()))? =
                Some(crate::clock::now());
        }
        if full && !paused && away.is_empty() && scan.waits.is_empty() {
            peers.drop_removed(&mut report.unsure)?;
        }
        Ok(true)
    }

    fn note_kept_look_passed(&self) -> Result<()> {
        if self.kept_look_due()?
            && state::journaled(&*self.core.conn()?)?
                .iter()
                .any(state::Journaled::looked_for)
        {
            *self
                .kept_looked
                .lock()
                .map_err(|_| CoreError::Store("the kept look's record was poisoned".into()))? =
                Some(crate::clock::now());
        }
        Ok(())
    }

    fn kept_look_due(&self) -> Result<bool> {
        let looked = *self
            .kept_looked
            .lock()
            .map_err(|_| CoreError::Store("the kept look's record was poisoned".into()))?;
        Ok(looked.is_none_or(|at| crate::clock::now() >= at + KEPT_LOOK))
    }

    pub(super) fn met_unanswered(&self) {
        self.unanswered_met
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    pub(super) fn kept_look_at(&self) -> Result<Option<std::time::Instant>> {
        let unanswered = self
            .unanswered_met
            .swap(false, std::sync::atomic::Ordering::Relaxed);
        if !unanswered
            && !state::journaled(&*self.core.conn()?)?
                .iter()
                .any(state::Journaled::looked_for)
        {
            return Ok(None);
        }
        let mut looked = self
            .kept_looked
            .lock()
            .map_err(|_| CoreError::Store("the kept look's record was poisoned".into()))?;
        // The pass has looked by now, so a look that was due is not due again
        // until a later one, and the watch does not wake for it at once.
        if unanswered && looked.is_none_or(|at| crate::clock::now() >= at + KEPT_LOOK) {
            *looked = Some(crate::clock::now());
        }
        let at = *looked.get_or_insert_with(crate::clock::now);
        Ok(Some(at + KEPT_LOOK))
    }

    #[cfg(test)]
    pub(super) fn age_kept_look(&self, by: Duration) {
        if let Some(at) = self.kept_looked.lock().unwrap().as_mut() {
            *at = at.checked_sub(by).expect("an instant that far back");
        }
    }

    /// folder-files/missing-file-trashed
    pub(super) fn decide_changed(
        &self,
        missing: &[(String, String)],
        settings: &Settings,
        sweep: &Sweep,
    ) -> Result<()> {
        for (path, item_id) in missing {
            let (held, bound) = {
                let conn = self.core.conn()?;
                (
                    crate::store::items_by_ids(&conn, std::slice::from_ref(item_id))?.pop(),
                    state::bound_at(&conn, path)?.filter(|bound| &bound.item_id == item_id),
                )
            };
            let (Some(item), Some(bound)) = (held, bound) else {
                continue;
            };
            if item.state == ItemState::Trashed || !self.holds(item_id, settings, &sweep.members) {
                continue;
            }
            let catalog = crate::catalog::load(&*self.core.conn()?)?;
            // Read first, so a change after it is one the delete finds.
            let Some(seen) = self.core.seen(item_id)? else {
                continue;
            };
            let (edge_types, names) = sweep.shown(self, &catalog)?;
            let changed =
                self.changed_while_missing(seen.item(), &bound, (&catalog, edge_types, names))?;
            sweep
                .decided
                .borrow_mut()
                .insert(item_id.clone(), (seen, changed));
        }
        Ok(())
    }

    pub(super) fn let_go_missing(
        &self,
        path: &str,
        item_id: &str,
        settings: &Settings,
        peers: &Peers<'_>,
        sweep: &Sweep,
        letting: Letting,
    ) -> Result<Missing> {
        let (held, bound, journaled) = {
            let conn = self.core.conn()?;
            let journaled = state::journaled_at(&conn, path, item_id)?;
            if state::is_carried(&conn, item_id)?
                && journaled
                    .as_ref()
                    .and_then(state::Journaled::away)
                    .is_none()
            {
                return Ok(Missing::Carried);
            }
            // The item has its file at another path, or misses it there too: either way this path is no question of its own.
            if let Some(other) = state::every_bound_to_item(&conn, item_id)?
                .into_iter()
                .find(|bound| bound.path != path)
            {
                let tx = conn.unchecked_transaction()?;
                state::journal_clear(&tx, path, item_id)?;
                Self::unbind_item_at(&tx, path, item_id)?;
                tx.commit()?;
                return Ok(Missing::BoundAt(other.path));
            }
            (
                crate::store::items_by_ids(&conn, &[item_id.to_string()])?.pop(),
                state::bound_at(&conn, path)?.filter(|bound| bound.item_id == item_id),
                journaled,
            )
        };
        let trash = letting == Letting::Trash;
        let away = journaled
            .as_ref()
            .and_then(state::Journaled::away)
            .filter(|_| !trash);
        if let Some(bound) = bound
            .as_ref()
            .filter(|bound| bound.bases.copy_of.is_some() && bound.bases.waiting())
        {
            let taken = match letting {
                Letting::Trash => None,
                _ => match self.copy_taken(bound, peers)? {
                    Ok(taken) => taken,
                    Err(unsure) => return self.hold_missing(path, item_id, unsure),
                },
            };
            match taken {
                Some((true, _)) => return self.let_go_copy_asked(bound, letting, true),
                // An answered copy another directory holds is an ordinary move.
                Some((false, Taken::Copy)) => {}
                _ => return self.let_go_copy_asked(bound, letting, false),
            }
        }
        let mut leaves = true;
        let missing = if let Some(item) = held.filter(|item| item.state != ItemState::Trashed) {
            // It can leave the bin after the sweep found it there.
            if letting == Letting::Waiting && away.is_none() {
                return Ok(Missing::Changed("its removal waits"));
            }
            let holds = self.holds(item_id, settings, &sweep.members);
            let catalog = crate::catalog::load(&*self.core.conn()?)?;
            let file_item = bytes_of(&item, &catalog).is_some();
            let unsent = match &bound {
                Some(bound) => super::drain::left_unsent(&*self.core.conn()?, bound)?.is_some(),
                None => false,
            };
            let lost = match (&bound, &journaled) {
                (Some(bound), _) => Lost {
                    unsent,
                    ..Lost::from(bound)
                },
                (None, Some(row)) => Lost::from(row),
                (None, None) => Lost {
                    path,
                    item_id,
                    identity: None,
                    content_hash: None,
                    unsent: false,
                },
            };
            let among = if trash { Among::Readable } else { Among::Every };
            // Found where that folder had no file of the item, so the file it binds to the item since is this one.
            let arrived = journaled.as_ref().is_some_and(state::Journaled::arriving);
            let held_here = holds && !arrived;
            let look = match (peers.moved_to(&lost, held_here, file_item, among), away) {
                (Look::Moved, _) => Look::Moved,
                (_, Some(away)) => Look::Unsure(away.clone()),
                (Look::Unsure(_), _) if trash => Look::Nowhere,
                (look, _) => look,
            };
            match look {
                Look::Moved => {
                    leaves = !holds;
                    Missing::Moved
                }
                Look::Arriving => {
                    state::journal_keep(
                        &*self.core.conn()?,
                        path,
                        item_id,
                        Some(&state::Kept::Arriving),
                    )?;
                    return Ok(Missing::Arriving);
                }
                Look::Unsure(unsure) => return self.hold_missing(path, item_id, unsure),
                // It counts toward a large removal from now on.
                Look::Nowhere if arrived && matches!(letting, Letting::Sweep | Letting::Quick) => {
                    state::journal_restart(&*self.core.conn()?, path, item_id)?;
                    return Ok(Missing::Changed("the folder it moved to has it no more"));
                }
                Look::Nowhere if bound.as_ref().is_some_and(state::Bound::unproven) => {
                    if !trash {
                        state::journal_keep(&*self.core.conn()?, path, item_id, None)?;
                    }
                    return Ok(Missing::Changed(
                        "it is held, not sent, until the file is settled",
                    ));
                }
                Look::Nowhere => {
                    let mut decided = sweep.decided.borrow_mut().remove(item_id);
                    let mut attempts = 0;
                    let put_back = || -> Result<Option<Missing>> {
                        let Some(bound) = &bound else {
                            return Ok(None);
                        };
                        match self.file_at(&self.root.join(path)) {
                            Ok(false) if trash => Ok(None),
                            // Its place can go away while the sweep decides.
                            Ok(false) => match self.away_now(path, &bound.volume) {
                                Some(away) if away.linked() => {
                                    self.hold_missing(path, item_id, away).map(Some)
                                }
                                Some(_) => Ok(Some(Missing::Changed("its place cannot be read"))),
                                None => Ok(None),
                            },
                            Ok(true) if trash => {
                                Ok(Some(Missing::Changed("a file is at its path again")))
                            }
                            Ok(true) => {
                                // No longer missing, so a scan that moves the file elsewhere finds no row to delete the item by.
                                state::journal_clear(&*self.core.conn()?, path, item_id)?;
                                Ok(Some(Missing::Changed("a file is at its path again")))
                            }
                            Err(error) => {
                                let reason = format!("its path cannot be checked ({error})");
                                if !trash {
                                    let kept = state::Kept::Unsure(state::Unsure::why(&reason));
                                    state::journal_keep(
                                        &*self.core.conn()?,
                                        path,
                                        item_id,
                                        Some(&kept),
                                    )?;
                                }
                                Ok(Some(Missing::Unsure(reason)))
                            }
                        }
                    };
                    loop {
                        // Neither a decision made earlier in the sweep nor the file-item read looks at the disk.
                        if let Some(missing) = put_back()? {
                            return Ok(missing);
                        }
                        if attempts == 0
                            && !trash
                            && let Some(unsure) = peers.withheld()
                        {
                            let reason = unsure.reason.clone();
                            let kept = state::Kept::Unsure(unsure);
                            state::journal_keep(&*self.core.conn()?, path, item_id, Some(&kept))?;
                            return Ok(Missing::Unsure(reason));
                        }
                        let (seen, changed) = match decided.take() {
                            Some(decided) => decided,
                            None => {
                                // Read first, so a change after it is one the delete finds.
                                let Some(seen) = self.core.seen(item_id)? else {
                                    break Missing::Gone;
                                };
                                if seen.item().state == ItemState::Trashed {
                                    break Missing::Gone;
                                }
                                // No pull writes the file of an item the query no longer holds, so the person's delete of it stands.
                                let changed = match bound.as_ref().filter(|_| holds) {
                                    Some(bound) => {
                                        let (edge_types, names) = sweep.shown(self, &catalog)?;
                                        self.changed_while_missing(
                                            seen.item(),
                                            bound,
                                            (&catalog, edge_types, names),
                                        )?
                                    }
                                    None => false,
                                };
                                (seen, changed)
                            }
                        };
                        if changed && !trash || attempts == DECIDE_ATTEMPTS {
                            if !trash {
                                state::journal_keep(&*self.core.conn()?, path, item_id, None)?;
                            }
                            return Ok(Missing::Changed(
                                "its item changed while Marfa was deciding",
                            ));
                        }
                        if letting == Letting::Quick && self.core.refuse_removing(item_id).is_ok() {
                            return Ok(Missing::Unwalked);
                        }
                        #[cfg(debug_assertions)]
                        crate::fault::hold(|| format!("folder-sweep-decided:{item_id}"));
                        // Restoring a file changes neither its item nor its edges, so the queued delete would not notice.
                        if let Some(missing) = put_back()? {
                            return Ok(missing);
                        }
                        // Queued only while the item is as the decision read it, so a change heard meanwhile is decided again.
                        // A removal out for the item answers for it; the journal keeps the path meanwhile.
                        let delete = || -> Result<Option<bool>> {
                            if self.core.refuse_removing(item_id).is_err() {
                                return Ok(None);
                            }
                            state::note_left(&*self.core.conn()?, &self.folder, item_id, path)?;
                            match self.core.delete_item_at(item_id, &seen) {
                                Err(error) if removal_holds(&error) => Ok(None),
                                deleted => Ok(Some(deleted?.is_some())),
                            }
                        };
                        let deleted = if trash {
                            delete()?
                        } else {
                            match peers.while_alone(delete)? {
                                Ok(deleted) => deleted,
                                Err(unsure) => {
                                    let reason = unsure.reason.clone();
                                    let kept = state::Kept::Unsure(unsure);
                                    state::journal_keep(
                                        &*self.core.conn()?,
                                        path,
                                        item_id,
                                        Some(&kept),
                                    )?;
                                    return Ok(Missing::Unsure(reason));
                                }
                            }
                        };
                        match deleted {
                            None => {
                                state::add_removal_wait(&*self.core.conn()?, path)?;
                                return Ok(Missing::Changed("a removal holds its item"));
                            }
                            Some(true) => break Missing::Deleted,
                            Some(false) => attempts += 1,
                        }
                    }
                }
            }
        // With no binding, the file would come back as a new item.
        } else if let Some(away) = away {
            return Ok(Missing::Unsure(away.reason.clone()));
        } else {
            Missing::Gone
        };
        if letting == Letting::Quick && matches!(missing, Missing::Gone) {
            return Ok(Missing::Unwalked);
        }
        // Before the binding goes, so a failure leaves it for the next pass.
        if leaves {
            self.end_placement(item_id, path)?;
        }
        let conn = self.core.conn()?;
        let tx = conn.unchecked_transaction()?;
        state::journal_clear(&tx, path, item_id)?;
        Self::unbind_item_at(&tx, path, item_id)?;
        state::end_carried(&tx, item_id)?;
        tx.commit()?;
        Ok(missing)
    }

    fn copy_bound_at(&self, path: &str, item_id: &str) -> Result<Option<state::Bound>> {
        Ok(state::bound_at(&*self.core.conn()?, path)?
            .filter(|bound| bound.item_id == item_id && bound.bases.copy_of.is_some()))
    }

    fn hold_missing(&self, path: &str, item_id: &str, unsure: state::Unsure) -> Result<Missing> {
        let reason = unsure.reason.clone();
        let kept = state::Kept::Unsure(unsure);
        state::journal_keep(&*self.core.conn()?, path, item_id, Some(&kept))?;
        Ok(Missing::Unsure(reason))
    }

    // folder-files/unproven-copy-moved-handed: whether this directory still asks for the copy, and how another directory took the file.
    fn copy_taken(
        &self,
        bound: &state::Bound,
        peers: &Peers<'_>,
    ) -> Result<std::result::Result<Option<(bool, Taken)>, state::Unsure>> {
        let taken = match peers.taken(bound, &self.folder) {
            Ok(Some(taken)) => taken,
            other => return Ok(other.map(|_| None)),
        };
        let asked = state::copy_asked(&*self.core.conn()?, bound)?.is_some();
        Ok(Ok(Some((asked, taken))))
    }

    fn copy_unsent(&self, bound: &state::Bound) -> Result<bool> {
        let conn = self.core.conn()?;
        let mut asked = false;
        for id in bound.bases.sent_writes() {
            let Some(write) = crate::store::queued_write(&conn, &id)? else {
                continue;
            };
            if may_be_made(&conn, &write)? {
                return Ok(false);
            }
            asked = true;
        }
        Ok(asked)
    }

    /// folder-files/unproven-copy-deleted: a file gone before its copy was answered bins nothing; a copy unsent or refused is withdrawn, and one the server may have made is kept.
    // folder-files/unproven-copy-moved-handed, folder-files/unproven-copy-moved-handed-waiting: with `handed`, every request for the copy goes, sent or not, with the copy's writes waiting on it.
    fn let_go_copy_asked(
        &self,
        bound: &state::Bound,
        letting: Letting,
        handed: bool,
    ) -> Result<Missing> {
        let conn = self.core.conn()?;
        let tx = conn.unchecked_transaction()?;
        let mut asked = Vec::new();
        for id in bound.bases.sent_writes() {
            let Some(write) = crate::store::queued_write(&tx, &id)? else {
                continue;
            };
            if !handed && may_be_made(&tx, &write)? {
                drop(tx);
                if letting != Letting::Trash {
                    state::journal_keep(&conn, &bound.path, &bound.item_id, None)?;
                }
                return Ok(Missing::Changed(
                    "the conflicted copy asked for it may have been made",
                ));
            }
            asked.push(write);
        }
        for write in asked.iter().rev() {
            let (own, held): (Vec<_>, Vec<_>) = crate::store::held_for(&tx, &write.id)?
                .into_iter()
                .partition(|waiting| {
                    handed && waiting.item_id.as_deref() == Some(bound.item_id.as_str())
                });
            for waiting in own.iter().rev() {
                crate::store::withdraw(&tx, waiting, &[])?;
            }
            crate::store::withdraw(&tx, write, &held)?;
        }
        crate::row_writes::flush(&tx)?;
        state::journal_clear(&tx, &bound.path, &bound.item_id)?;
        Self::unbind_item_at(&tx, &bound.path, &bound.item_id)?;
        tx.commit()?;
        Ok(Missing::Gone)
    }
}

// Whether the server may have what `write`, a request for a conflicted copy or a later save of its file, asked for.
fn may_be_made(conn: &rusqlite::Connection, write: &crate::model::QueuedWrite) -> Result<bool> {
    let sent = crate::store::last_sent_seq(conn, &write.id)?.is_some();
    Ok(!super::conflicts::refused_copy(write) && (sent || !state::unsent(write)))
}

enum Again {
    Now,
    IfMoved(String),
    No,
}

// What an unchanged document's edges wait for.
#[derive(Default, PartialEq)]
struct Later {
    // The copy moved since this moment.
    moved: Option<String>,
    // One of these paths is bound.
    came: Vec<String>,
    // The record awaits an embed the document does not show.
    stale: bool,
}

impl Later {
    fn of(again: Again, awaited: &[state::Awaited], shown: &[OnDisk]) -> Later {
        let named = |embed: &OnDisk, by: &state::Awaited| embed.named.as_ref() == Some(by);
        Later {
            moved: match again {
                Again::IfMoved(at) => Some(at),
                Again::Now | Again::No => None,
            },
            came: shown
                .iter()
                .filter(|embed| awaited.iter().any(|by| named(embed, by)))
                .filter_map(|embed| match &embed.target {
                    Target::At(at) => Some(at.clone()),
                    _ => None,
                })
                .collect(),
            stale: awaited
                .iter()
                .any(|by| !shown.iter().any(|embed| named(embed, by))),
        }
    }

    fn over(&self, conn: &rusqlite::Connection, now: &str) -> Result<bool> {
        if self.stale || self.moved.as_ref().is_some_and(|at| at != now) {
            return Ok(true);
        }
        for at in &self.came {
            if state::bound_at(conn, at)?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn edges_again(bound: &state::Bound) -> Again {
    if matches!(
        bound.held,
        Some(Hold::EdgesWaiting(_) | Hold::EdgesRemoving(_))
    ) || bound.writes.refused.iter().any(|refused| {
        matches!(refused.change, state::Change::Edge { .. }) && copy_refused(refused)
    }) {
        return Again::Now;
    }
    if !matches!(bound.held, Some(Hold::Edges(_))) {
        return Again::No;
    }
    match &bound.writes.rejudge {
        Some(state::Rejudge::Moved(at)) => Again::IfMoved(at.clone()),
        Some(state::Rejudge::FileChanged) => Again::No,
        None => Again::Now,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::{HOLDS_NUL, NOT_UTF8};

    #[test]
    fn the_scan_keeps_no_text_of_a_document_that_is_not_text() {
        let binary: Vec<u8> = (0..4096).map(|at| 0x80 | (at % 64) as u8).collect();
        let wide = "wide\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        for name in ["a.md", "a.markdown", "a.txt"] {
            let (text, reason) = kept_text(Path::new(name), &binary);
            assert_eq!((text.as_str(), reason), ("", Some(NOT_UTF8)), "{name}");
            let (text, reason) = kept_text(Path::new(name), &wide);
            assert_eq!((text.as_str(), reason), ("", Some(HOLDS_NUL)), "{name}");
            // The witness: the same name with text in it keeps the text.
            let (text, reason) = kept_text(Path::new(name), b"a note\n");
            assert_eq!((text.as_str(), reason), ("a note\n", None), "{name}");
        }
        let (text, reason) = kept_text(Path::new("a.bin"), &binary);
        assert_eq!((text.as_str(), reason), ("", None));
    }
}
