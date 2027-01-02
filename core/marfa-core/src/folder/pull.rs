use std::collections::{BTreeMap, BTreeSet};

use super::bases::{self, Bases, Generation, Since};
use super::basing;
use super::lines;
use super::selective::{Pick, Selection};
use super::shown;
use super::{
    ATTACHMENT_EDGE, Among, BoundFiles, Catalog, CoreError, EdgeTypes, FOLDER_TYPE, Flagged,
    Folder, HashMap, HashSet, Item, ItemState, Lists, Look, Metadata, Mode, Names, OFlags, Path,
    Peers, Result, Serialize, Settings, SettingsFileReport, Uncarried, Value, beside, bytes_of,
    carries_frontmatter, cleaned, document, executable, fields, identity, is_document, landing,
    line_of, name_of, names, path_of, placement, plainly_inside, read_file, stat_metadata, state,
    suited,
};
use crate::model::Verdict;
use crate::store::restored::{CHECKS_PENDING, OWN_WRITE_UNREAD};
use marfa_rules::resolve::file_names;

pub(super) type Basis<'a> = (&'a Catalog, &'a EdgeTypes, &'a Names);

#[derive(Clone, Copy)]
enum Found<'a> {
    InPlace(&'a str),
    Departed,
}

fn shown_state(front: &serde_json::Map<String, Value>) -> Option<ItemState> {
    match front.get(fields::STATE_FIELD) {
        None | Some(Value::Null) => Some(ItemState::Active),
        Some(Value::String(state)) if state == "active" => Some(ItemState::Active),
        Some(Value::String(state)) if state == "archived" => Some(ItemState::Archived),
        Some(_) => None,
    }
}

const PULL_ATTEMPTS: usize = 3;

fn refuse_unless_held(conn: &rusqlite::Connection, item_id: &str) -> Result<()> {
    if crate::store::item_held(conn, item_id)? {
        Ok(())
    } else {
        Err(crate::reach::Context::changed())
    }
}

pub(super) fn unchecked_copy(error: &CoreError) -> bool {
    matches!(error, CoreError::StreamIncomplete { reason, .. } if reason == CHECKS_PENDING || reason == OWN_WRITE_UNREAD)
}

pub fn copy_changed(error: &CoreError) -> bool {
    matches!(error, CoreError::StreamIncomplete { reason, .. } if reason == "local_copy_changed")
}

/// The server answered a read with no proof of what the credential may read, which a hydration can mend.
pub(super) fn unproven(error: &CoreError) -> bool {
    matches!(error, CoreError::CopyExpired { reason, .. } if reason == "reach_invalid")
}

fn ends_the_folder_pass(error: &CoreError) -> bool {
    crate::drain::ends_the_drain(error) || matches!(error, CoreError::Canceled)
}

struct Renaming<'a> {
    reserved: HashMap<String, Vec<crate::model::Edge>>,
    lists: &'a Lists,
}

fn only_its_line_differs(
    bound: &state::Bound,
    written: Option<&document::Presentation>,
    rendering: &Rendering<'_>,
) -> bool {
    match (&bound.presentation, written) {
        (Some(was), Some(written)) => was.clone().with(fields::VERSION_FIELD, None).agrees(
            &written.clone().with(fields::VERSION_FIELD, None),
            rendering.edge_types,
        ),
        _ => false,
    }
}

/// folder-files/delete-unshown-change
fn renamed_lines_set_aside(
    mut agreed: document::Presentation,
    presented: &document::Presentation,
    bound: &state::Bound,
    (links, lines): (&[String], &[state::Line]),
    edge_types: &EdgeTypes,
) -> document::Presentation {
    for (field, value) in presented.front() {
        if !edge_types.is_name(field) {
            continue;
        }
        let in_field = |line: &&state::Line| {
            let edge = edge_types.get(&line.edge_type);
            edge.and_then(|edge| edge.name_at(line.end)) == Some(field)
        };
        // A body link whose name answers to nothing yet is rendered as a line of its edge.
        let items = |links: &[String], lines: &[state::Line]| -> HashSet<String> {
            let linked = links.iter().filter(|_| field == super::LINK_EDGE);
            let lines = lines.iter().filter(in_field).map(|line| &line.other);
            lines.chain(linked).cloned().collect()
        };
        if items(&bound.links, &bound.lines) == items(links, lines) {
            agreed = agreed.with(field, Some(value.clone()));
        }
    }
    agreed
}

fn journaled_for(conn: &rusqlite::Connection, path: &str, item_id: &str) -> Result<bool> {
    Ok(state::journaled_at(conn, path, item_id)?.is_some())
}

struct Rendering<'a> {
    context: std::cell::RefCell<crate::reach::Context>,
    catalog: &'a Catalog,
    edge_types: &'a EdgeTypes,
    names: &'a Names,
    lists: &'a Lists,
    peers: &'a Peers<'a>,
    members: &'a HashSet<String>,
    pick: Option<&'a Pick>,
    in_place: InPlace<'a>,
    bound_files: std::cell::OnceCell<super::embeds::Files>,
}

// Let go of together, because each letting go reads the whole queue.
struct InPlace<'a> {
    core: &'a crate::Core,
    blobs: std::cell::RefCell<Vec<String>>,
}

impl<'a> InPlace<'a> {
    fn of(core: &'a crate::Core) -> Self {
        InPlace {
            core,
            blobs: Default::default(),
        }
    }

    fn found(&self, blob: &str) {
        self.blobs.borrow_mut().push(blob.into());
    }

    fn let_go(&self) {
        self.core.let_go_blobs(&self.blobs.take());
    }
}

impl Drop for InPlace<'_> {
    fn drop(&mut self) {
        self.let_go();
    }
}

impl Rendering<'_> {
    // The embeds a pulled document waits on a file for: not one whose file the folder has, which no edge joins to it.
    fn awaited(
        &self,
        conn: &rusqlite::Connection,
        host: &str,
        unanswered: Vec<state::Awaited>,
    ) -> Result<Vec<state::Awaited>> {
        if unanswered.is_empty() {
            return Ok(unanswered);
        }
        let files = match self.bound_files.get() {
            Some(files) => files,
            None => {
                let paths: Vec<String> = state::bound_paths(conn)?
                    .into_iter()
                    .map(|(path, _)| path)
                    .collect();
                self.bound_files
                    .get_or_init(|| super::embeds::Files::of(&paths))
            }
        };
        Ok(unanswered
            .into_iter()
            .filter(|embed| files.answering(host, embed).is_none())
            .collect())
    }

    fn bind(&self, conn: &rusqlite::Connection, bound: &state::Bound) -> Result<()> {
        self.context
            .borrow_mut()
            .change_pins(conn, || state::bind(conn, bound))
    }

    fn unbind(&self, conn: &rusqlite::Connection, path: &str) -> Result<()> {
        self.context
            .borrow_mut()
            .change_pins(conn, || state::unbind(conn, path))
    }
}

const EDIT_WAITS: &str = "an edit of it waits to be sent";

pub(super) enum Departing {
    No,
    Kept,
    Unread(String),
    Yes,
    // Its item has left, and no file is at its path.
    Absent,
    /// Marked to be put back, never written, and its item has left.
    Unwritten,
}

enum PlacementWrite {
    Done,
    Waiting,
    Refused,
}

struct Placing<'a> {
    item: &'a Item,
    bound: Option<state::Bound>,
    want: String,
    // The path its placement named when the pull read it, or the one the pull gave it since.
    placed: std::cell::RefCell<Option<String>>,
    rank: placement::Rank,
    claim: placement::Rank,
}

impl Placing<'_> {
    fn stays(&self) -> bool {
        self.bound
            .as_ref()
            .is_some_and(|bound| bound.path == self.want)
    }
}

#[derive(Debug, Default)]
pub(super) struct PullPlan {
    pub(super) write: usize,
    pub(super) beside: usize,
    pub(super) left: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct PullReport {
    pub written: usize,
    pub rewritten: usize,
    pub moved: usize,
    pub unchanged: usize,
    pub skipped: usize,
    pub absent: usize,
    pub unwritten: usize,
    /// Files the pull left because a program holds them open for writing,
    /// which a later pull writes once it closes them.
    pub busy: usize,
    pub revived: usize,
    /// Items whose path the folder does not write to: left out by its lists,
    /// inside a package or another folder, or not a path inside the folder.
    /// Not a status of a file, which `outside` also names for a file the
    /// folder does not take.
    pub outside: usize,
    pub beside: usize,
    pub unsuited: usize,
    pub unplaced: usize,
    pub placed: usize,
    /// Placements the pull ended, for the files it took away.
    pub ended: usize,
    pub removed: usize,
    /// Of `removed`, the files of items purged.
    pub purged: usize,
    pub kept: usize,
    pub paused: usize,
    pub unmatched: usize,
    pub elsewhere: usize,
    /// Documents whose body the pull rewrote so their links follow an item
    /// retitled since they were written. Each rewrite is queued, not yet
    /// answered.
    pub relinked: usize,
    /// Documents whose links to a retitled item the pull left as they were
    /// because of an error, which the next pull tries again.
    pub unrelinked: usize,
    pub settings: SettingsFileReport,
    pub flagged: Vec<Flagged>,
    pub uncarried: Vec<Uncarried>,
    pub embeds: Vec<Flagged>,
    /// The limit a download or a read of the pull met. It asked for no file's bytes after it, and counts each such file in `absent`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limited: Option<super::Limited>,
    /// The pull queued edges of a conflicted copy.
    #[serde(skip)]
    pub linked: bool,
    /// The pull marked a file for the next scan to send, which nothing else asks a watch to run.
    #[serde(skip)]
    pub marked: bool,
    /// The pull left files until the server says which version of their item it holds.
    #[serde(skip)]
    pub unasked: bool,
    /// Why the pull wrote nothing, where the folder's directory is gone.
    pub root_gone: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum NotWritten {
    Unwritten,
    Busy,
    Outside,
    Unsuited,
    Absent,
}

impl PullReport {
    /// Adds what an earlier pull of the same work did, and what it alone tells.
    pub(super) fn add_writes(&mut self, other: &PullReport) {
        self.written += other.written;
        self.rewritten += other.rewritten;
        self.moved += other.moved;
        self.revived += other.revived;
        self.placed += other.placed;
        self.ended += other.ended;
        self.removed += other.removed;
        self.purged += other.purged;
        self.relinked += other.relinked;
        self.unrelinked += other.unrelinked;
        self.marked |= other.marked;
        self.linked |= other.linked;
        super::turns::tell_first(&mut self.flagged, other.told_once());
    }

    pub(super) fn not_written(
        &mut self,
        why: NotWritten,
        item: &str,
        path: &str,
        reason: impl Into<String>,
    ) {
        let (count, flag) = match why {
            NotWritten::Unwritten => (&mut self.unwritten, "unwritten"),
            NotWritten::Busy => (&mut self.busy, "busy"),
            NotWritten::Outside => (&mut self.outside, "outside"),
            NotWritten::Unsuited => (&mut self.unsuited, "unsuited"),
            NotWritten::Absent => (&mut self.absent, "absent"),
        };
        *count += 1;
        self.flagged.push(Flagged {
            path: path.to_string(),
            flag,
            reason: reason.into(),
            item: Some(item.to_string()),
            over_limit: false,
        });
    }
}

const NO_FREE_NAME: &str = "another item has its path, and there is no free numbered name beside it: other files take them or the folder's lists leave them out";

// folder-files/placement-bound-elsewhere-reason
const BOUND_THERE: &str = "another item's file is at the path";

const SETTLED_THERE: &str = "another item's file is at the path, and there is no free numbered name beside it: other files take them or the folder's lists leave them out";

pub(super) const NOT_INSIDE: &str = "it is not inside the folder: a directory on its path is a symbolic link or no longer a directory";

fn beyond_a_link(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotADirectory || super::is_loop(error)
}

pub(super) enum TakenNow {
    Present,
    Absent,
    Unsure(String),
}

pub(super) const REMOVING: &str = "removing";

// Keyed by folded path: on a volume that folds case, another file can take the path under another case.
pub(super) struct Removing<T>(HashMap<String, T>);

impl<T> Default for Removing<T> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<T> Removing<T> {
    fn insert(&mut self, path: &str, value: T) {
        self.0.insert(marfa_rules::names::folded(path), value);
    }

    pub(super) fn get(&self, path: &str) -> Option<&T> {
        if self.0.is_empty() {
            return None;
        }
        self.0.get(&marfa_rules::names::folded(path))
    }
}

enum Settles {
    Clear,
    End(String),
    Held(String),
}

const LINKED: &str = "a directory on its path is a symbolic link or no longer a directory";
const ANOTHER: &str = "another file is at its path";
const REMOVAL_UNSETTLED: &str = "Marfa has not settled a removal of the file at its path, so it writes nothing there until it does: `marfa folders status <DIR>` says why";
const NOT_A_FILE: &str = "something other than a file is at its path";
const UNREAD: &str = "Marfa cannot read its record of the removal, so it cannot tell whether the file at its path is the one it was removing";
const UNWALKED: &str = "Marfa stopped while it took this file away. Its path is empty, and Marfa has not yet read every directory of the folder to check that the file did not move. Its item is not deleted. It settles once Marfa can read every directory of the folder: `marfa folders status <DIR>` lists each directory it cannot read";
const MOVED: &str = "Marfa stopped while it took this file away, and the file is now at another path in the folder. Its item is not deleted. It settles once a scan moves the item to that path";
const WITHDRAWN: &str = "Marfa stopped while it took this file away, and the file is still under the name Marfa gave it while it moved it. Its item is not deleted. It settles at the next scan that may change files, such as `marfa folders scan <DIR>`";

fn held_removal(why: &str) -> String {
    if why == Folder::UNTOLD || why == ANOTHER || why == UNREAD {
        return format!(
            "{why}. To keep the local file, move it outside the synced folder and run `marfa folders scan <DIR>`. The item stays in Marfa."
        );
    }
    format!(
        "Marfa stopped while it took this file away, and cannot tell whether the file is still there: {why}. Its item is not deleted while it cannot tell; once the path holds the file as it was, or a removal reaches the file again, it settles"
    )
}

fn withdrawn_from(conn: &rusqlite::Connection, path: &str) -> Result<bool> {
    Ok(state::displaced(conn)?.into_iter().flatten().any(|row| {
        row.displacement.kind == landing::Displaced::Withdraw
            && super::joined(&row.dir, &row.displacement.target) == path
    }))
}

// Bytes the folder has a record of, that the record does not say: written over or removed, they take text no item holds with them.
pub(super) fn misread(bound: &state::Bound, found: &[u8]) -> bool {
    carries_frontmatter(Path::new(&bound.path))
        && bound.blob.is_none()
        && state::hash(found) == bound.content_hash
        && bound.presentation.as_ref().is_some_and(|agreed| {
            std::str::from_utf8(found).is_ok_and(|text| {
                let read = document::read(text);
                read.unreadable.is_some() || read.body != agreed.body()
            })
        })
}

pub(super) enum TakenAway {
    Ended(usize),
    Kept,
    Held(String),
    Refused(String),
    Busy(String),
}

pub(super) fn new_name(item: &Item, catalog: &Catalog) -> String {
    let title = item
        .properties
        .get(fields::title_field(catalog, &item.r#type))
        .and_then(Value::as_str)
        .filter(|title| !title.trim().is_empty())
        .unwrap_or(&item.id);
    if bytes_of(item, catalog).is_some() {
        let mime_type = item.properties.get("mime_type").and_then(Value::as_str);
        name_from_title(title, needed_extension(title, mime_type).as_deref())
    } else {
        name_from_title(title, Some(".md"))
    }
}

fn needed_extension(title: &str, mime_type: Option<&str>) -> Option<String> {
    if !names::split_extension(&names::title_stem(title))
        .1
        .is_empty()
    {
        return None;
    }
    let extension = crate::blob::extension_for_mime(mime_type?)?;
    (!is_document(Path::new(&format!("a.{extension}")))).then(|| format!(".{extension}"))
}

fn name_from_title(title: &str, extension: Option<&str>) -> String {
    let stem = names::title_stem(title);
    match extension {
        Some(extension) => names::fitted(&stem, extension),
        None => {
            let (stem, extension) = names::split_extension(&stem);
            names::fitted(stem, extension)
        }
    }
}

impl Folder {
    fn title_path(
        &self,
        item_id: &str,
        path: &str,
        title: &str,
        renaming: &Renaming<'_>,
    ) -> Option<String> {
        let renamed = format!(
            "{}{}",
            marfa_rules::resolve::dir_of(path),
            names::renamed_for(name_of(path), title)
        );
        let taken = |candidate: &str| {
            !marfa_rules::names::same(candidate, path)
                && (self.exists(self.root.join(candidate))
                    || renaming
                        .reserved
                        .get(&marfa_rules::names::folded(candidate))
                        .is_some_and(|edges| edges.iter().any(|edge| edge.from_id != item_id)))
        };
        let renamed = if taken(&renamed) {
            beside(&renamed, taken)?
        } else {
            renamed
        };
        self.writes_at(renaming.lists, &renamed).then_some(renamed)
    }

    /// Pulls again from the start where the copy changed under it, such as a
    /// catch-up applying a purge, since what it read is then stale.
    pub fn pull(&self) -> Result<PullReport> {
        self.refuse_while_stopped()?;
        self.pull_with(None)
    }

    pub(super) fn pull_selecting(&self, selection: &mut Selection) -> Result<PullReport> {
        self.pull_with(Some(selection))
    }

    fn pull_with(&self, selection: Option<&mut Selection>) -> Result<PullReport> {
        let pulled = self.pull_writing(selection);
        if !pulled.as_ref().is_ok_and(super::scoped::keeps_the_files) {
            self.forget_inventory();
        }
        pulled
    }

    fn pull_writing(&self, mut selection: Option<&mut Selection>) -> Result<PullReport> {
        self.refuse_while_waiting()?;
        let _log = self.core.long_log()?;
        let mut earlier = PullReport::default();
        let mut attempts = 1;
        let mut relinking = true;
        loop {
            let mut report = PullReport::default();
            match self.pull_into(None, &mut report, selection.as_deref_mut()) {
                Ok(false) => {
                    earlier.add_writes(&report);
                    if let Some(selection) = selection.as_deref_mut() {
                        selection.widen();
                    }
                }
                Ok(true) => {
                    if std::mem::take(&mut relinking) && self.relink(&mut report)? {
                        earlier.add_writes(&report);
                        continue;
                    }
                    report.add_writes(&earlier);
                    report.root_gone = report.root_gone.or_else(|| self.root_gone());
                    return Ok(report);
                }
                Err(error) if copy_changed(&error) && attempts < PULL_ATTEMPTS => {
                    earlier.add_writes(&report);
                    attempts += 1;
                }
                Err(error) => return Err(error),
            }
        }
    }

    // Writes the item to the file it is bound at, and to no other. Answers what a later pull does instead, where it can't.
    pub(super) fn write_alone(&self, item_id: &str, online: bool) -> Result<Option<String>> {
        let _log = self.core.long_log()?;
        if crate::store::restored::stream_unchecked(&*self.core.conn()?)? {
            return Err(CoreError::StreamIncomplete {
                reason: CHECKS_PENDING.into(),
                server: None,
            });
        }
        self.refuse_while_unread()?;
        let settings = self.settings()?;
        let (item, bound, left) = {
            let conn = self.core.conn()?;
            let item = crate::store::item_by_id(&conn, item_id)?;
            // As `departing` reads it: a pull leaves the file of an item it can't tell went.
            let left =
                !crate::store::item_held(&conn, item_id)? && !crate::store::purged(&conn, item_id)?;
            (item, state::bound_to_item(&conn, item_id)?, left)
        };
        let item = item.filter(|item| settings.holds_state(item.state));
        let (Some(item), Some(bound)) = (item, bound) else {
            let said = match left {
                true => {
                    "its item is gone, so the file still holds its own text; delete the file, or change it and push to make a new item of it"
                }
                false => {
                    "its item is in the bin or no longer in the folder, so the next push takes the file away"
                }
            };
            return Ok(Some(said.into()));
        };
        self.writers.fresh();
        let (catalog, edge_types) = self.edge_catalog()?;
        let mut report = PullReport::default();
        let work = [(item, false)];
        if online {
            self.hold_edge_ends(&work, &edge_types, &catalog, false, &mut report.limited)?;
        }
        let names = Names::load(&*self.core.conn()?, &catalog, &BoundFiles)?;
        let context = crate::reach::Context::capture(&*self.core.conn()?)?;
        let entry = Placing {
            item: &work[0].0,
            want: bound.path.clone(),
            placed: std::cell::RefCell::new(Some(bound.path.clone())),
            bound: Some(bound),
            rank: placement::unplaced_rank(true),
            claim: placement::unplaced_rank(true),
        };
        let rendering = Rendering {
            context: std::cell::RefCell::new(context),
            catalog: &catalog,
            edge_types: &edge_types,
            names: &names,
            lists: &settings.lists()?,
            peers: &Peers::of(self, None),
            members: &self.members(&settings)?,
            pick: None,
            in_place: InPlace::of(&self.core),
            bound_files: Default::default(),
        };
        let withheld = self.withheld()?;
        self.write_placed(&entry, &rendering, &withheld, None, &mut report)?;
        drop(rendering);
        self.forget_inventory();
        self.flush_landed()
            .map_err(|error| CoreError::Io(error.to_string()))?;
        self.settle_retained()?;
        let left = report.flagged.pop();
        Ok(left.map(|left| format!("the next push writes the item's text ({})", left.reason)))
    }

    pub(super) fn pull_into(
        &self,
        planning: Option<&mut PullPlan>,
        report: &mut PullReport,
        selection: Option<&mut Selection>,
    ) -> Result<bool> {
        self.writers.fresh();
        let pulled = self.pull_into_ordered(planning, report, selection);
        let flushed = self.flush_landed();
        match (pulled, flushed) {
            (Ok(done), Ok(())) => {
                self.settle_retained()?;
                report.flagged.extend(self.take_kept()?);
                Ok(done)
            }
            (Err(error), _) => Err(error),
            (Ok(_), Err(error)) => Err(CoreError::Io(error.to_string())),
        }
    }

    fn pull_into_ordered(
        &self,
        planning: Option<&mut PullPlan>,
        report: &mut PullReport,
        mut selection: Option<&mut Selection>,
    ) -> Result<bool> {
        if let Some(gone) = self.root_gone() {
            report.root_gone = Some(gone);
            return Ok(true);
        }
        let context = crate::reach::Context::capture(&*self.core.conn()?)?;
        self.seed_unseeded()?;
        self.settle_displaced()?;
        self.settle_landings()?;
        // A run can have ended at an answer it did not record. After the landings: one can bring back a record from before the answer.
        self.settle_answers()?;
        if planning.is_none() {
            self.settle_links_met()?;
            // While the files still show the text a conflicted copy took.
            report.linked |= self.link_copies(&mut report.flagged)?;
        }
        let mut pick = match &selection {
            Some(selection) => Some(selection.begin(self)?),
            None => None,
        };
        let settings = self.settings()?;
        let lists = settings.lists()?;
        // Before the items: a text read before the placement that came with it would take the file back.
        let renaming = Renaming {
            reserved: self.placed_here()?,
            lists: &lists,
        };
        let (catalog, edge_types) = {
            let conn = self.core.conn()?;
            (crate::catalog::load(&conn)?, EdgeTypes::load(&conn)?)
        };
        let narrow = match (selection.as_deref_mut(), pick.as_mut()) {
            (Some(selection), Some(pick)) if planning.is_none() => {
                selection.narrow(self, pick, &settings, &catalog)?
            }
            _ => None,
        };
        let (mut members, query_members, items, completeness) = match &narrow {
            Some(narrow) => {
                let conn = self.core.conn()?;
                let read: Vec<String> = narrow.read.iter().cloned().collect();
                (
                    narrow.members.union(&narrow.shown).cloned().collect(),
                    narrow.members.clone(),
                    crate::store::items_by_ids(&conn, &read)?,
                    crate::store::read_completeness(&conn)?,
                )
            }
            None => {
                let ids = self.core.held_ids_by(&*self.holds_by(&settings)?)?;
                let members: HashSet<String> = ids.into_iter().collect();
                let held = self.core.held_items()?;
                (members.clone(), members, held.rows, held.completeness)
            }
        };
        if completeness != crate::model::Completeness::Complete {
            return Err(CoreError::HydrationIncomplete);
        }
        if crate::store::restored::stream_unchecked(&*self.core.conn()?)? {
            return Err(CoreError::StreamIncomplete {
                reason: CHECKS_PENDING.into(),
                server: None,
            });
        }
        self.refuse_while_unread()?;
        #[cfg(test)]
        super::test_support::READ_ITEMS.with(|read| read.set(read.get() + items.len()));
        let (bound_items, carried): (HashSet<String>, HashMap<String, state::Carried>) = {
            let conn = self.core.conn()?;
            let carried = state::every_carried(&conn)?
                .into_iter()
                .map(|record| (record.item_id().to_string(), record))
                .collect();
            (state::item_ids(&conn)?, carried)
        };
        // Before any file is written: one disproven file stops the whole folder.
        let unasked = match planning {
            Some(_) => HashSet::new(),
            None => self.ask_descents(&context, report)?,
        };
        for item in items.iter().filter(|item| bound_items.contains(&item.id)) {
            let record = state::records_of(&*self.core.conn()?, &item.id)?
                .into_iter()
                .next();
            if let Some(record) = record
                && self.disproven(&record.bound, item)?
                && let Some(stopped) = crate::store::restored::rolled_back(&*self.core.conn()?)?
            {
                return Err(stopped);
            }
        }
        let mut work: Vec<(Item, bool)> = Vec::new();
        let mut skipped: Vec<String> = Vec::new();
        for item in items {
            if members.contains(&item.id) {
                work.push((item, false));
            } else if !bound_items.contains(&item.id) && item.r#type != FOLDER_TYPE {
                skipped.push(item.id);
            }
        }
        let outside: Vec<String> = bound_items
            .iter()
            .filter(|id| !members.contains(*id))
            .filter(|id| {
                narrow
                    .as_ref()
                    .is_none_or(|narrow| narrow.read.contains(*id))
            })
            .cloned()
            .collect();
        let held = crate::store::items_by_ids(&*self.core.conn()?, &outside)?;
        let peers = Peers::of(self, None);
        let (files, documents): (Vec<Item>, Vec<Item>) = held
            .into_iter()
            .filter(|item| settings.holds_state(item.state) && planning.is_none())
            .partition(|item| bytes_of(item, &catalog).is_some());
        work.extend(documents.into_iter().map(|item| (item, true)));
        let (unread, pinned) = self.hold_edge_ends(
            &work,
            &edge_types,
            &catalog,
            narrow.is_none(),
            &mut report.limited,
        )?;
        if let (Some(selection), Some(pick), Some(_)) =
            (selection.as_deref_mut(), pick.as_ref(), &narrow)
        {
            selection.name_pinned(self, pick, &catalog, &pinned)?;
        }
        let withheld = self.withheld()?;
        let hosts = self.document_hosts(&work, &withheld, &settings, &catalog, &renaming)?;
        let mut embedded = self.embedded(&hosts, &members, &catalog, renaming.lists)?;
        self.report_unread(&hosts, &unread, &mut embedded)?;
        work.extend(files.into_iter().map(|item| (item, true)));
        report.embeds = embedded.reports;
        #[cfg(debug_assertions)]
        crate::fault::hold(|| "folder-pull-embedded");
        let mut placed_before: Vec<_> = renaming.reserved.values().flatten().collect();
        placed_before.retain(|edge| embedded.at.contains_key(&edge.from_id));
        placed_before.sort_by_key(|edge| std::cmp::Reverse(placement::rank_of(edge)));
        let placed_before: HashMap<&str, _> = placed_before
            .into_iter()
            .map(|edge| (edge.from_id.as_str(), edge))
            .collect();
        let missing: Vec<String> = embedded
            .at
            .keys()
            .filter(|id| !work.iter().any(|(item, _)| &item.id == *id))
            .cloned()
            .collect();
        let found = crate::store::items_by_ids(&*self.core.conn()?, &missing)?;
        for (item, unmatched) in &mut work {
            *unmatched &= !embedded.at.contains_key(&item.id);
        }
        let mut gone_with = HashSet::new();
        for (item, unmatched) in &work {
            if *unmatched && self.left_with_its_documents(&item.id, &settings)? {
                gone_with.insert(item.id.clone());
            }
        }
        work.retain(|(item, _)| !gone_with.contains(&item.id));
        work.extend(
            found
                .into_iter()
                .filter(|item| matches!(item.state, ItemState::Active | ItemState::Archived))
                .map(|item| (item, false)),
        );
        members.extend(
            work.iter()
                .filter(|(item, _)| embedded.at.contains_key(&item.id))
                .map(|(item, _)| item.id.clone()),
        );
        report.skipped = match &narrow {
            Some(_) => {
                let unbound: i64 = self.core.conn()?.query_row(
                    "SELECT COUNT(*) FROM items WHERE type != ?1
                      AND id NOT IN (SELECT item_id FROM folder_files)
                      AND id NOT IN (SELECT item_id FROM folder_carried)",
                    [FOLDER_TYPE],
                    |row| row.get(0),
                )?;
                usize::try_from(unbound).unwrap_or_default().saturating_sub(
                    members
                        .iter()
                        .filter(|id| !bound_items.contains(*id))
                        .count(),
                )
            }
            None => skipped.iter().filter(|id| !members.contains(*id)).count(),
        };
        let shown: HashSet<String> = members.difference(&query_members).cloned().collect();
        let loaded = match &narrow {
            Some(_) => None,
            None => Some(Names::load(&*self.core.conn()?, &catalog, &BoundFiles)?),
        };
        let names = match (&loaded, selection.as_deref()) {
            (Some(names), _) => names,
            (None, Some(selection)) => selection.names().expect("a narrow pull's baseline"),
            (None, None) => unreachable!("a narrow pull has a selection"),
        };
        if let (Some(selection), Some(pick), None) = (selection.as_deref(), &mut pick, &narrow) {
            selection.choose(self, pick, &settings, names)?;
        }
        report.unplaced = withheld.values().filter(|held| held.refused()).count();
        let mut placing: Vec<Placing> = Vec::new();
        let mut unmatched_ids: Vec<String> = work
            .iter()
            .filter(|(item, unmatched)| *unmatched && !carried.contains_key(&item.id))
            .map(|(item, _)| item.id.clone())
            .collect();
        let new_outside = self.new_outside_state()?;
        unmatched_ids.extend(
            new_outside
                .iter()
                .filter(|id| !unmatched_ids.contains(id))
                .cloned()
                .collect::<Vec<_>>(),
        );
        report.unmatched = unmatched_ids.len();
        state::set_unmatched(&*self.core.conn()?, &unmatched_ids)?;
        let journal = state::journaled(&*self.core.conn()?)?;
        let deleted: HashSet<(String, String)> = journal
            .iter()
            .map(|row| (row.path.clone(), row.item_id.clone()))
            .collect();
        let held: HashSet<String> = journal
            .iter()
            .filter(|row| matches!(row.kept, Some(state::Kept::Unsure(_))))
            .map(|row| row.item_id.clone())
            .collect();
        let kept: HashMap<(String, String), state::Kept> = journal
            .into_iter()
            .filter_map(|row| Some(((row.path, row.item_id), row.kept?)))
            .collect();
        let volumes = super::detached::Volumes::default();
        let places = self.places(&volumes);
        let away: HashSet<&str> = kept
            .iter()
            .filter(|(_, kept)| kept.away().is_some())
            .map(|((_, item_id), _)| item_id.as_str())
            .collect();
        let mut held_paths: HashMap<String, placement::Rank> = HashMap::new();
        for (item, unmatched) in &work {
            if item.version == 0 {
                continue;
            }
            if self.new_outside_waits(&item.id)? {
                continue;
            }
            if let Some(record) = carried.get(&item.id) {
                if away.contains(item.id.as_str()) {
                    continue;
                }
                report.flagged.push(Flagged {
                    path: record.home.clone(),
                    flag: "carried",
                    reason: format!(
                        "its file is now {}, which the folder holds for its name or does not send, so the pull writes no second file",
                        record.carrier()
                    ),
                    item: Some(item.id.clone()),
                    over_limit: false,
                });
                continue;
            }
            let bound = {
                let conn = self.core.conn()?;
                state::bound_to_item(&conn, &item.id)?
            };
            let text_held = bound.as_ref().map_or(Ok(false), |bound| {
                lines::text_held(&*self.core.conn()?, bound)
            })?;
            if let Some(bound) = bound.as_ref().filter(|bound| {
                (text_held
                    || bound.holds_refusal()
                    // A rename a scan has yet to send.
                    || bound.writes.renamed_from.is_some()
                        && bound.content_hash != super::removal::PUT_BACK)
                    && !(deleted.contains(&(bound.path.clone(), item.id.clone()))
                        && !self.exists(self.root.join(&bound.path)))
            }) {
                let claim = match self.placement(&item.id)? {
                    Some(edge)
                        if path_of(&edge)
                            .is_some_and(|path| placement::same_path(path, &bound.path)) =>
                    {
                        placement::claim_of(&edge, item)
                    }
                    _ => placement::unplaced_claim(true, item),
                };
                held_paths.insert(marfa_rules::names::folded(&bound.path), claim);
                continue;
            }
            if *unmatched
                && bound
                    .as_ref()
                    .is_some_and(|bound| !self.exists(self.root.join(&bound.path)))
            {
                continue;
            }
            // Recreating the file before the receiving scan can turn a move into a copy.
            if let Some(bound) = &bound
                && deleted.contains(&(bound.path.clone(), item.id.clone()))
                && !self.is_file(self.root.join(&bound.path))
            {
                match kept.get(&(bound.path.clone(), item.id.clone())) {
                    Some(state::Kept::Arriving) => {
                        report.elsewhere += 1;
                        continue;
                    }
                    Some(state::Kept::Unsure(_)) => continue,
                    None if places.away(&bound.path, &bound.volume).is_some() => continue,
                    None => {}
                }
            }
            if bound.is_none() && held.contains(&item.id) {
                continue;
            }
            let unanswered = match bound.is_none().then(|| peers.arriving(&item.id)) {
                Some(Ok(true)) => {
                    report.elsewhere += 1;
                    continue;
                }
                Some(Err(unsure)) => Some(unsure.reason),
                _ => None,
            };
            let placed = self.placement(&item.id)?;
            let shown_at = embedded.at.get(&item.id);
            let read = shown_at
                .and_then(|_| placed_before.get(item.id.as_str()).copied())
                .or(placed.as_ref());
            let read = std::cell::RefCell::new(placement::placed_path(read));
            let Some(want) = shown_at
                .cloned()
                .or_else(|| {
                    self.path_for(
                        item,
                        placed.as_ref(),
                        bound.as_ref(),
                        &withheld,
                        &settings,
                        &catalog,
                        &renaming,
                    )
                })
                .map(|want| match &bound {
                    Some(bound) if marfa_rules::names::same(&bound.path, &want) => {
                        bound.path.clone()
                    }
                    _ => want,
                })
            else {
                let named = placed.as_ref().and_then(path_of).unwrap_or_default();
                report.not_written(
                    NotWritten::Outside,
                    &item.id,
                    named,
                    "the placement's path has a `..` in it, or names no file",
                );
                continue;
            };
            if let Some(reason) = self.not_writing_at(&lists, &want) {
                report.not_written(NotWritten::Outside, &item.id, &want, reason);
                continue;
            }
            if !suited(item, &want, &catalog) {
                report.not_written(
                    NotWritten::Unsuited,
                    &item.id,
                    &want,
                    "a file at the path would be another kind of file than the item",
                );
                continue;
            }
            if let Some(reason) = unanswered {
                report.not_written(NotWritten::Unwritten, &item.id, &want, reason);
                continue;
            }
            let settled = bound.as_ref().is_some_and(|bound| bound.path == want);
            let (rank, claim) = match &placed {
                Some(edge) => (
                    placement::claim_of(edge, item),
                    placement::claim_of(edge, item),
                ),
                None => (
                    placement::unplaced_rank(settled),
                    placement::unplaced_claim(settled, item),
                ),
            };
            placing.push(Placing {
                item,
                bound,
                want,
                placed: read,
                rank,
                claim,
            });
        }
        if narrow.is_some() && self.wants_a_path_held_elsewhere(&placing)? {
            return Ok(false);
        }
        let wanted: HashSet<String> = placing
            .iter()
            .map(|entry| marfa_rules::names::folded(&entry.want))
            .collect();
        let mut taken: HashMap<String, usize> = HashMap::new();
        let mut beside_held: HashSet<&str> = HashSet::new();
        let mut claiming: Vec<usize> = (0..placing.len()).collect();
        claiming.sort_by(|&a, &b| placing[a].claim.cmp(&placing[b].claim));
        let mut nameless: HashSet<usize> = HashSet::new();
        let mut numbered: HashSet<usize> = HashSet::new();
        let numbered_beside = |entry: &Placing<'_>, taken: &HashMap<String, usize>| {
            let own = entry.bound.as_ref().map(|bound| bound.path.as_str());
            beside(&entry.want, |candidate| {
                let name = marfa_rules::names::folded(candidate);
                // The lists first: the disk check walks every parent directory.
                !(lists.takes(candidate)
                    && !taken.contains_key(&name)
                    && !held_paths.contains_key(&name)
                    && (own == Some(candidate) || !wanted.contains(&name))
                    && self.writes_at(&lists, candidate)
                    && (own == Some(candidate) || !self.exists(self.root.join(candidate))))
            })
        };
        for index in claiming {
            let asked = marfa_rules::names::folded(&placing[index].want);
            // folder-documents/same-name-beside-held-file, folder-files/placement-collision-held
            let held_here = held_paths
                .get(&asked)
                .is_some_and(|held| *held < placing[index].claim);
            if held_here || taken.contains_key(&asked) {
                if held_here {
                    beside_held.insert(placing[index].item.id.as_str());
                }
                if let Some(name) = numbered_beside(&placing[index], &taken) {
                    placing[index].want = name;
                    numbered.insert(index);
                    report.beside += 1;
                } else {
                    let entry = &placing[index];
                    let settled = !held_here
                        && entry
                            .bound
                            .as_ref()
                            .is_some_and(|bound| bound.path == entry.want);
                    let Some(claimant) = taken.get(&asked).copied().filter(|_| settled) else {
                        // folder-files/placement-collision-none-free
                        report.not_written(
                            NotWritten::Unwritten,
                            &entry.item.id,
                            &entry.want,
                            NO_FREE_NAME,
                        );
                        nameless.insert(index);
                        continue;
                    };
                    // folder-files/placement-collision-none-free-settled
                    taken.insert(asked, index);
                    if numbered.remove(&claimant) {
                        report.beside -= 1;
                    }
                    if let Some(name) = numbered_beside(&placing[claimant], &taken) {
                        placing[claimant].want = name;
                        numbered.insert(claimant);
                        report.beside += 1;
                        taken.insert(
                            marfa_rules::names::folded(&placing[claimant].want),
                            claimant,
                        );
                    } else {
                        report.not_written(
                            NotWritten::Unwritten,
                            &placing[claimant].item.id,
                            &placing[claimant].want,
                            SETTLED_THERE,
                        );
                        nameless.insert(claimant);
                    }
                    continue;
                }
            }
            taken.insert(marfa_rules::names::folded(&placing[index].want), index);
        }
        let mut placing: Vec<_> = placing
            .into_iter()
            .enumerate()
            .filter(|(index, _)| !nameless.contains(index))
            .map(|(_, entry)| entry)
            .collect();
        // A document's lines name its files as they're named now, so a file that moves goes first.
        let stays = |entry: &Placing<'_>| {
            bytes_of(entry.item, &catalog).is_none()
                || (entry.bound.as_ref()).is_none_or(|bound| bound.path == entry.want)
        };
        placing.sort_by(|a, b| (stays(a), &a.rank).cmp(&(stays(b), &b.rank)));
        if let Some(plan) = planning {
            let bound: Vec<String> = state::bound_paths(&*self.core.conn()?)?
                .into_iter()
                .map(|(path, _)| path)
                .collect();
            for entry in placing.iter().filter(|entry| entry.bound.is_none()) {
                if beside_held.contains(entry.item.id.as_str()) {
                    plan.write += 1;
                    plan.beside += 1;
                } else if held_paths.contains_key(&marfa_rules::names::folded(&entry.want)) {
                    plan.left += 1;
                } else if bound
                    .iter()
                    .any(|path| marfa_rules::names::same(path, &entry.want))
                {
                    plan.write += 1;
                    plan.beside += 1;
                } else if !self.exists(self.root.join(&entry.want)) {
                    plan.write += 1;
                } else {
                    plan.left += 1;
                }
            }
            return Ok(true);
        }
        let leaving: HashSet<String> = placing
            .iter()
            .filter_map(|entry| {
                entry
                    .bound
                    .as_ref()
                    .filter(|bound| bound.path != entry.want)
            })
            .map(|bound| marfa_rules::names::folded(&bound.path))
            .collect();
        let mut renaming_to: Vec<(String, String)> = Vec::new();
        for entry in &placing {
            if !entry.stays()
                && let Some(bound) = &entry.bound
                && file_names(&bound.path) != file_names(&entry.want)
            {
                renaming_to.push((entry.want.clone(), entry.item.id.clone()));
            }
        }
        let renamed: BTreeSet<String> = renaming_to.iter().map(|(_, id)| id.clone()).collect();
        let names_renamed = |entry: &Placing<'_>| {
            let mut lines = entry.bound.iter().flat_map(|bound| &bound.lines);
            lines.any(|line| renamed.contains(&line.other))
        };
        let mut names = std::borrow::Cow::Borrowed(names);
        if !renamed.is_empty() {
            let to = names.to_mut();
            to.refresh(&*self.core.conn()?, &catalog, &renamed, &renaming_to)?;
        }
        let mut waiting = Vec::new();
        context.same_copy(&*self.core.conn()?)?;
        let filesystem = crate::reach::Context::capture(&*self.core.conn()?)?;
        let rendering = Rendering {
            context: std::cell::RefCell::new(filesystem),
            catalog: &catalog,
            edge_types: &edge_types,
            names: &names,
            lists: &lists,
            peers: &peers,
            members: &members,
            pick: pick.as_ref(),
            in_place: InPlace::of(&self.core),
            bound_files: Default::default(),
        };
        let mut refused: HashSet<String> = HashSet::new();
        let removing: HashSet<String> = state::taken(&*self.core.conn()?)?
            .into_iter()
            .map(|(path, _)| marfa_rules::names::folded(&path))
            .collect();
        #[cfg(debug_assertions)]
        crate::fault::gate("gate-folder-pull-read");
        for entry in &placing {
            context.same_copy(&*self.core.conn()?)?;
            if unasked.contains(&entry.item.id) {
                refused.insert(marfa_rules::names::folded(&entry.want));
                continue;
            }
            // folder-guards/unmatched-remove-held-unwritten
            if let Some(path) = std::iter::once(entry.want.as_str())
                .chain(entry.bound.as_ref().map(|bound| bound.path.as_str()))
                .filter(|_| !removing.is_empty())
                .find(|path| removing.contains(&marfa_rules::names::folded(path)))
            {
                report.not_written(
                    NotWritten::Unwritten,
                    &entry.item.id,
                    path,
                    REMOVAL_UNSETTLED,
                );
                refused.insert(marfa_rules::names::folded(&entry.want));
                continue;
            }
            if names_renamed(entry) && entry.stays() {
                continue;
            }
            match self.write_placed(entry, &rendering, &withheld, Some(&leaving), report)? {
                PlacementWrite::Waiting => waiting.push(entry),
                PlacementWrite::Refused => {
                    refused.insert(marfa_rules::names::folded(&entry.want));
                }
                PlacementWrite::Done => {}
            }
        }
        for entry in waiting {
            context.same_copy(&*self.core.conn()?)?;
            if matches!(
                self.write_placed(entry, &rendering, &withheld, None, report)?,
                PlacementWrite::Refused
            ) {
                refused.insert(marfa_rules::names::folded(&entry.want));
            }
        }
        // folder-documents/edge-line-retitled: notes can name each other, so no order of writing them once is enough.
        let mut naming = placing;
        naming.retain(|entry| {
            names_renamed(entry) && !refused.contains(&marfa_rules::names::folded(&entry.want))
        });
        for mut entry in naming {
            context.same_copy(&*self.core.conn()?)?;
            entry.bound = state::bound_to_item(&*self.core.conn()?, &entry.item.id)?;
            if entry.stays()
                && matches!(
                    self.write_placed(&entry, &rendering, &withheld, None, report)?,
                    PlacementWrite::Refused
                )
            {
                refused.insert(marfa_rules::names::folded(&entry.want));
            }
        }
        context.same_copy(&*self.core.conn()?)?;
        self.remove_departed(
            &members,
            &settings,
            &lists,
            (&refused, &unasked),
            &rendering,
            report,
        )?;
        if crate::fault::named("copy-changes-after-pull-effects").is_some() {
            static CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            if CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                crate::reach::pins_changed(&*self.core.conn()?)?;
                context.check(&*self.core.conn()?)?;
            }
        }
        report.flagged.extend({
            let conn = self.core.conn()?;
            state::bound_held_or_refused(&conn)?
                .into_iter()
                .flat_map(|bound| {
                    let held = bound
                        .held
                        .as_ref()
                        .map(|held| Flagged::of(&bound.path, held));
                    let refused = bound
                        .writes
                        .refused
                        .iter()
                        .rev()
                        .find(|refused| {
                            !matches!(refused.change, state::Change::DefaultEdge { .. })
                        })
                        .map(|refused| Flagged {
                            path: bound.path.clone(),
                            flag: "refused",
                            reason: refused.reason.clone(),
                            item: None,
                            over_limit: false,
                        });
                    let default = bound
                        .writes
                        .refused
                        .iter()
                        .rev()
                        .find(|refused| matches!(refused.change, state::Change::DefaultEdge { .. }))
                        .map(|refused| {
                            Flagged::default_edge_refused(&bound.path, refused.reason.clone())
                        });
                    held.into_iter().chain(refused).chain(default)
                })
                .collect::<Vec<_>>()
        });
        report.uncarried = fields::uncarried(&catalog, &edge_types, |r#type| {
            settings.holds_type(&catalog, r#type)
        });
        context.same_copy(&*self.core.conn()?)?;
        report.settings = self.write_settings_if_moved()?;
        drop(rendering);
        if let Some(narrow) = &narrow {
            report.unchanged += narrow.unread;
        }
        if let (Some(selection), Some(pick)) = (selection, pick) {
            match loaded {
                Some(names) => selection.end(pick, &settings, names, query_members, shown),
                None => selection.end_narrow(pick, shown),
            }
        }
        Ok(true)
    }

    fn wants_a_path_held_elsewhere(&self, placing: &[Placing<'_>]) -> Result<bool> {
        let placed: HashSet<&str> = placing.iter().map(|entry| entry.item.id.as_str()).collect();
        let held: HashMap<String, String> = state::bound_paths(&*self.core.conn()?)?
            .into_iter()
            .filter(|(_, item_id)| !placed.contains(item_id.as_str()))
            .map(|(path, item_id)| (marfa_rules::names::folded(&path), item_id))
            .collect();
        Ok(placing
            .iter()
            .any(|entry| held.contains_key(&marfa_rules::names::folded(&entry.want))))
    }

    fn keep_executable(
        &self,
        item: &Item,
        want: &str,
        context: &crate::reach::Context,
    ) -> Result<()> {
        if !self.keeps_permissions() {
            return Ok(());
        }
        let path = self.root.join(want);
        let wanted = executable::held(item);
        let Ok((directory, name)) = self.location(&path, false) else {
            return Ok(());
        };
        let Ok(file) = directory.open_file(Path::new(&name), OFlags::RDONLY, Mode::empty()) else {
            return Ok(());
        };
        let Ok(metadata) = file.metadata() else {
            return Ok(());
        };
        if executable::of(&metadata) == wanted {
            return Ok(());
        }
        let conn = self.core.conn()?;
        context.check(&conn)?;
        let read = state::stat_of(&conn, want)?;
        if read.is_some()
            && read == stat_metadata(&metadata)
            && (!wanted || executable::quarantine(&file).is_ok())
        {
            let _ = executable::set(&file, wanted);
        }
        Ok(())
    }

    /// `folder-sync/pull-rate-limit-stops`: past a limit, only the bytes this device holds are given.
    fn pulled_blob_file(
        &self,
        blob: &str,
        limited: Option<super::Limited>,
        in_place: &InPlace<'_>,
    ) -> Result<std::fs::File> {
        if limited.is_none() {
            // A fetch is refused where the volume has too little room for it.
            in_place.let_go();
            return self.core.blob_file(blob);
        }
        self.core
            .held_blob_file(blob)?
            .ok_or_else(|| CoreError::BytesAbsent {
                hash: blob.to_string(),
                reason: "the server is limiting requests, so they were not asked for".into(),
            })
    }

    fn write_placed(
        &self,
        entry: &Placing<'_>,
        rendering: &Rendering<'_>,
        withheld: &placement::Withheld,
        leaving: Option<&HashSet<String>>,
        report: &mut PullReport,
    ) -> Result<PlacementWrite> {
        if let Some(how) = crate::fault::named("copy-changes-during-pull") {
            static CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let call = CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if match how.as_str() {
                "once" => call == 0,
                "twice" => call < 2,
                "thrice" => call < 3,
                "second" => call == 1,
                _ => true,
            } {
                crate::reach::pins_changed(&*self.core.conn()?)?;
            }
        }
        #[cfg(debug_assertions)]
        if crate::fault::fails(|| "folder-pull-copy-changes") {
            crate::reach::pins_changed(&*self.core.conn()?)?;
        }
        rendering.context.borrow().check(&*self.core.conn()?)?;
        let Placing {
            item, bound, want, ..
        } = entry;
        let (item, want) = (*item, want.clone());
        let catalog = rendering.catalog;
        if let Some(bound) = bound
            && bound.path == want
            && rendering.pick.is_some_and(|pick| pick.skips(&item.id))
            && self.exists(self.root.join(&want))
        {
            return self.stay(entry, bound, rendering, withheld, report);
        }
        let path = self.root.join(&want);
        let (bytes, wrote, lines) = match bytes_of(item, catalog) {
            Some(blob) => {
                let on_disk = bound
                    .as_ref()
                    .and_then(|bound| self.read(self.root.join(&bound.path)).ok())
                    .filter(|found| {
                        crate::blob::named(blob)
                            .is_ok_and(|named| crate::blob::name_of(found) == named)
                    });
                match on_disk {
                    Some(found) => {
                        rendering.in_place.found(blob);
                        (found, Default::default(), Vec::new())
                    }
                    None => match self
                        .pulled_blob_file(blob, report.limited, &rendering.in_place)
                        .map(|file| read_file(&file))
                    {
                        Ok(Ok(found)) => (found, Default::default(), Vec::new()),
                        Err(
                            error @ (CoreError::Unauthorized { .. }
                            | CoreError::RenewalFailed(_)
                            | CoreError::Redirected { .. }),
                        ) => return Err(error),
                        Ok(Err(error)) => {
                            report.not_written(
                                NotWritten::Absent,
                                &item.id,
                                &want,
                                format!("its bytes could not be read: {error}"),
                            );
                            return Ok(PlacementWrite::Done);
                        }
                        Err(error) => {
                            report.limited = report.limited.or(super::Limited::by(&error));
                            report.not_written(
                                NotWritten::Absent,
                                &item.id,
                                &want,
                                format!("its bytes could not be fetched: {error}"),
                            );
                            return Ok(PlacementWrite::Done);
                        }
                    },
                }
            }
            None => {
                let typed = bound
                    .as_ref()
                    .filter(|bound| carries_frontmatter(Path::new(&bound.path)))
                    .and_then(|bound| self.read_text(self.root.join(&bound.path)).ok())
                    .map(|text| document::read(&text));
                let rendered = self.render(
                    item,
                    &want,
                    Some(item.version),
                    catalog,
                    rendering.edge_types,
                    (
                        rendering.names,
                        typed.as_ref(),
                        bound.as_ref().map_or(&[][..], |bound| &bound.lines),
                    ),
                )?;
                rendering.context.borrow().check(&*self.core.conn()?)?;
                let text = match rendered.text {
                    Ok(text) => text,
                    Err(error) => {
                        report.not_written(
                            NotWritten::Unwritten,
                            &item.id,
                            &want,
                            error.to_string(),
                        );
                        return Ok(PlacementWrite::Refused);
                    }
                };
                let held =
                    lines::links_waiting(&*self.core.conn()?, bound.as_ref(), (item, catalog))?;
                (
                    text.into_bytes(),
                    (
                        rendered.links,
                        rendered.embeds,
                        rendering.awaited(&*self.core.conn()?, &want, rendered.unanswered)?,
                        held,
                    ),
                    rendered.lines,
                )
            }
        };
        rendering.context.borrow().check(&*self.core.conn()?)?;
        let hash = state::hash(&bytes);
        let presentation = if bytes_of(item, catalog).is_none() {
            std::str::from_utf8(&bytes).ok().map(|text| {
                if carries_frontmatter(Path::new(&want)) {
                    document::read(text)
                } else {
                    document::read_body(text)
                }
                .presentation()
            })
        } else {
            None
        };
        let ours = bound.as_ref().is_some_and(|bound| bound.path == want);
        if let Some(bound) = &bound
            && self.deleted_as_agreed(
                item,
                bound,
                (rendering.catalog, rendering.edge_types, rendering.names),
            )?
        {
            return Ok(PlacementWrite::Done);
        }

        // The bytes on the disk, not the mapping's memory of them: a file changed
        // since the scan read it, or one that cannot be read, is the person's.
        let agreed = |bound: &state::Bound| -> Result<std::result::Result<Vec<u8>, &str>> {
            if !bound.bases.sent_to_copies().is_empty() {
                return Ok(Err("its text waits to be sent to a conflicted copy"));
            }
            // folder-files/unproven-copy-edges
            if bound.bases.edges_due {
                return Ok(Err(
                    "its edge lines wait to be added to its conflicted copy",
                ));
            }
            if bound.writes.links_due.is_some() {
                return Ok(Err(
                    "its links wait for the conflicted copy that has its text",
                ));
            }
            Ok(match self.read(self.root.join(&bound.path)) {
                Ok(found) if state::hash(&found) == bound.content_hash => Ok(found),
                Ok(_) => Err("the file changed since the scan read it, and the next scan sends it"),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    if bound.content_hash != super::removal::PUT_BACK
                        && self.reaches(rendering.lists, &bound.path)
                        && !journaled_for(&*self.core.conn()?, &bound.path, &item.id)?
                    {
                        Err(
                            "the file is gone since the scan read it, and the next scan tells whether it moved",
                        )
                    } else {
                        Ok(Vec::new())
                    }
                }
                Err(_) => {
                    Err("the file could not be read to tell whether it changed since the scan")
                }
            })
        };
        let record = shown::shown(&*self.core.conn()?, &item.id)?;
        // folder-documents/behind-edges: a binding that carries this line, which the record never wrote, may have had other lines under it.
        let carried = bound
            .as_ref()
            .and_then(|bound| shown::carried(bound, None))
            .map(|line| line.min(item.version));
        // folder-documents/old-buffer-edges: `floor` and `before` count only where the item has no record yet.
        let written_record = |floor: Option<i64>, before: &[state::Line]| {
            carries_frontmatter(Path::new(&want)).then(|| shown::Shown {
                edges: Some(
                    match record.as_ref().and_then(|record| record.edges.as_ref()) {
                        Some(edges) => edges.raised(carried).written(item.version, &lines),
                        None => shown::EdgeRecord::first(floor, before, item.version, &lines),
                    },
                ),
                tags: Some(
                    match record.as_ref().and_then(|record| record.tags.as_ref()) {
                        Some(tags) => tags
                            .raised(carried)
                            .written(item.version, fields::Own::of(item)),
                        None => shown::TagRecord::first(
                            record.as_ref().and_then(shown::Shown::floor).or(floor),
                            item.version,
                            fields::Own::of(item),
                        ),
                    },
                ),
                original: record.as_ref().and_then(|record| record.original.clone()),
                original_tags: record
                    .as_ref()
                    .and_then(|record| record.original_tags.clone()),
            })
        };
        let in_place = match &bound {
            Some(bound) if ours && bound.content_hash == hash && self.exists(&path) => true,
            Some(bound) => {
                let left = |report: &mut PullReport, reason: &str| {
                    report.not_written(NotWritten::Unwritten, &item.id, &bound.path, reason);
                    Ok(PlacementWrite::Done)
                };
                let found = match agreed(bound)? {
                    Ok(found) => found,
                    Err(reason) => return left(report, reason),
                };
                let in_place = ours
                    && (bound.content_hash == hash
                        || self.behind_by_its_line_alone(item, bound, rendering)?);
                if !in_place && super::conflicts::uncopied(&*self.core.conn()?, bound)? {
                    report.marked = true;
                    return left(report, super::conflicts::UNCOPIED_LEFT);
                }
                if !in_place && misread(bound, &found) {
                    if !bound.writes.misread {
                        let mut marked = bound.clone();
                        marked.writes.misread = true;
                        rendering.bind(&*self.core.conn()?, &marked)?;
                        report.marked = true;
                    }
                    return left(
                        report,
                        "the file holds text its item does not, and the next scan sends it or says why it cannot",
                    );
                }
                in_place
            }
            None => false,
        };
        // Written back from a change made elsewhere, a file moved to another
        // folder here would read there as a copy; the moved file brings the
        // change to the item once that folder binds it. A move that cannot be
        // told yet is the grace sweep's to tell.
        if !in_place
            && let Some(bound) = bound
            && !self.exists(self.root.join(&bound.path))
            && journaled_for(&*self.core.conn()?, &bound.path, &item.id)?
        {
            match rendering.peers.moved_to(
                &bound.into(),
                rendering.members.contains(&item.id),
                bytes_of(item, catalog).is_some(),
                Among::Every,
            ) {
                Look::Nowhere => {}
                Look::Moved | Look::Arriving => {
                    report.elsewhere += 1;
                    return Ok(PlacementWrite::Done);
                }
                Look::Unsure(_) => return Ok(PlacementWrite::Done),
            }
        }
        let mut waiting = crate::store::waiting_writes_for_item(&*self.core.conn()?, &item.id)?;
        waiting.retain(|write| write.writes_item() && write.verdict != Some(Verdict::Dead));
        // Before the file goes there: a move that stopped part way would read as one the person made.
        if !ours
            && placement::placed_path(self.placement(&item.id)?.as_ref()) != *entry.placed.borrow()
        {
            return Ok(PlacementWrite::Done);
        }
        // A move goes as a rename first, so an editor holding the file
        // follows it, and only then are new bytes written over it.
        let moved = match bound {
            Some(old) if !ours && !self.exists(&path) => {
                self.move_bound(old, entry, (rendering, withheld))?
            }
            _ => None,
        };
        if let Some((_, placed)) = &moved {
            report.moved += 1;
            report.placed += usize::from(*placed);
        }
        let moved = moved.map(|(moved, _)| moved);
        let in_place = match &moved {
            Some(moved) if moved.content_hash == hash => true,
            Some(moved) => self.behind_by_its_line_alone(item, moved, rendering)?,
            None => in_place,
        };
        let bound = if moved.is_some() { &moved } else { bound };
        let ours = bound.as_ref().is_some_and(|bound| bound.path == want);
        let occupied = !in_place && !ours && self.exists(&path);
        // folder-files/adopted-file-previous-journal-kept
        let bound_to_another = || -> Result<bool> {
            let conn = self.core.conn()?;
            for (held, id) in state::bound_paths(&conn)? {
                if id != item.id
                    && marfa_rules::names::same(&held, &want)
                    && !journaled_for(&conn, &held, &id)?
                {
                    return Ok(true);
                }
            }
            Ok(false)
        };
        // folder-files/placement-collision-same-bytes
        let rebound = occupied
            && bound.is_none()
            && self.read(&path).is_ok_and(|found| found == bytes)
            && !bound_to_another()?;
        if occupied && !rebound {
            if leaving.is_some_and(|leaving| leaving.contains(&marfa_rules::names::folded(&want))) {
                return Ok(PlacementWrite::Waiting);
            }
            let mut withheld = false;
            {
                let conn = self.core.conn()?;
                for held in state::bound_held_or_refused(&conn)? {
                    withheld |= marfa_rules::names::same(&held.path, &want)
                        && (held.holds_refusal() || lines::text_held(&conn, &held)?);
                }
            }
            let reason = if withheld {
                "a held file is at the path, so the note waits until that file is no longer held, as its own status says"
            } else if bound_to_another()? {
                BOUND_THERE
            } else {
                "a file the folder did not write is at the path"
            };
            report.not_written(NotWritten::Unwritten, &item.id, &want, reason);
            return Ok(PlacementWrite::Done);
        }
        if rebound {
            // A buffer read before the folder took the file can carry its line, with lines this record never saw.
            let taken = written_record(Some(item.version), &[])
                .map(|taken| taken.proving_only(record.as_ref(), item.version));
            let volume = self.volume_now(&want);
            let conn = self.core.conn()?;
            refuse_unless_held(&conn, &item.id)?;
            let tx = conn.unchecked_transaction()?;
            if let Some(taken) = &taken {
                shown::keep(&tx, &item.id, taken)?;
            }
            rendering.bind(
                &tx,
                &state::Bound {
                    path: want.clone(),
                    item_id: item.id.clone(),
                    identity: None,
                    volume,
                    content_hash: hash.clone(),
                    presentation: presentation.clone(),
                    blob: bytes_of(item, catalog).map(str::to_string),
                    written_hash: Some(hash.clone()),
                    links: wrote.0,
                    embeds: wrote.1,
                    lines: lines.clone(),
                    edit_line: None,
                    held: None,
                    writes: state::Writes {
                        awaited: wrote.2,
                        ..state::Writes::default()
                    },
                    bases: {
                        let mut bases = Bases::fresh();
                        bases.add_written(
                            Generation {
                                bytes: Some(hash),
                                read_back: true,
                                ..Generation::written(
                                    item.version,
                                    bases::print_at(&tx, &item.id, item.version)?,
                                    carries_frontmatter(Path::new(&want)).then_some(item.version),
                                )
                            },
                            Since::Nothing,
                        );
                        bases
                    },
                },
            )?;
            tx.commit()?;
            state::journal_clear(&conn, &want, &item.id)?;
            report.unchanged += 1;
            if let Some(pick) = rendering.pick {
                pick.settle(&item.id);
            }
            return Ok(PlacementWrite::Done);
        }
        if in_place && let Some(bound) = bound {
            let found = self.found_as_written(item, bound, Found::InPlace(&hash), rendering)?;
            let left = self.left_in_place(
                item,
                found.as_ref().unwrap_or(bound),
                &hash,
                (catalog, rendering.edge_types),
            )?;
            return self.stay(
                entry,
                left.as_ref().or(found.as_ref()).unwrap_or(bound),
                rendering,
                withheld,
                report,
            );
        }

        let mut writes = bound
            .as_ref()
            .map(|bound| bound.writes.clone())
            .unwrap_or_default();
        writes.deferred_title = None;
        writes.misread = false;
        writes.awaited = wrote.2.clone();
        // A file with a refused change is written only once it is gone, and shows none of it then.
        writes.refused.retain(|refused| !refused.change.shown());
        let mut edit_line = bound.as_ref().and_then(|bound| bound.edit_line);
        if carries_frontmatter(Path::new(&want)) && !waiting.is_empty() {
            let mut lifted = false;
            for line in writes
                .queued
                .iter_mut()
                .filter(|queued| waiting.iter().any(|write| write.id == queued.id))
                .filter_map(|queued| queued.line.as_mut())
            {
                *line = (*line).max(item.version);
                lifted = true;
            }
            if !lifted {
                edit_line = Some(edit_line.unwrap_or(0).max(item.version));
            }
        }
        let mut bases = bound
            .as_ref()
            .map_or_else(Bases::fresh, |bound| bound.bases.clone());
        // The file now names its own item.
        bases.made_from = None;
        let line = carries_frontmatter(Path::new(&want)).then_some(item.version);
        // folder-documents/behind-edges: an item with a record but no binding was in the folder, so a buffer may carry its line.
        let taken = written_record(
            match bound.as_ref() {
                Some(bound) => shown::carried(
                    bound,
                    record
                        .as_ref()
                        .and_then(|record| record.tags.as_ref())
                        .map(shown::TagRecord::line),
                ),
                None => record.as_ref().map(|record| {
                    record
                        .tags
                        .as_ref()
                        .map_or(item.version, |tags| tags.line().max(item.version))
                }),
            },
            bound.as_ref().map_or(&[][..], |bound| &bound.lines),
        );
        if let Some(last) = waiting.last()
            && !bases.lift_waiting(line)
        {
            let on = bases.base_of(last.base_version);
            let written = Generation {
                read_back: true,
                ..Generation::sent(&last.id, item.version, line, true)
            };
            bases.add_sent(written, on);
        }
        let print = bases::print_at(&*self.core.conn()?, &item.id, item.version)?;
        let since = match bound {
            Some(bound) if bound.content_hash == hash => Since::Nothing,
            Some(bound) if only_its_line_differs(bound, presentation.as_ref(), rendering) => {
                Since::Line
            }
            // folder-files/unproven-copy-bound: the copy as its create left it differs from the file only in the lines the folder writes.
            Some(bound)
                if bound.bases.copy_of.is_some()
                    && bound.bases.answered_as(item.version, print.as_deref()) =>
            {
                Since::Line
            }
            _ => Since::Content,
        };
        let apart = basing::laid_over(
            &*self.core.conn()?,
            item,
            (&want, &bases, presentation.as_ref()),
            (catalog, rendering.edge_types),
        )?;
        bases.add_written(
            Generation {
                bytes: Some(hash.clone()),
                read_back: true,
                apart,
                ..Generation::written(item.version, print, line)
            },
            since,
        );
        // Its directory is made, where it has none, on the volume of the nearest one that stands.
        let volume = self.volume_now(&want);
        let binding = |identity: Option<String>| state::Bound {
            path: want.clone(),
            item_id: item.id.clone(),
            identity,
            volume: volume.clone(),
            content_hash: hash.clone(),
            presentation: presentation.clone(),
            blob: bytes_of(item, catalog).map(str::to_string),
            written_hash: Some(hash.clone()),
            links: wrote.0.clone(),
            embeds: wrote.1.clone(),
            lines: lines.clone(),
            edit_line,
            held: wrote.3.clone(),
            writes: state::Writes {
                landing: None,
                ..writes.clone()
            },
            bases: bases.clone(),
        };
        let before = state::bound_at(&*self.core.conn()?, &want)?;
        let over = bound
            .as_ref()
            .filter(|_| ours && self.exists(&path))
            .map(|bound| bound.content_hash.clone());
        let file_item = bytes_of(item, catalog).is_some();
        // Bound before the write, so the scan never reads it back; a path the
        // filesystem refuses, or a write that fails part way, leaves the old
        // file, and every other, as it was.
        let conn = self.core.conn()?;
        if crate::fault::named("purge-during-pull").as_deref() == Some(item.id.as_str()) {
            crate::store::purge_item(&conn, &item.id)?;
        }
        refuse_unless_held(&conn, &item.id)?;
        // Kept before the write lands: a crash between leaves a record that proves less, never more.
        let tx = conn.unchecked_transaction()?;
        if let Some(taken) = &taken {
            shown::keep(&tx, &item.id, taken)?;
        }
        rendering.bind(
            &tx,
            &state::Bound {
                writes: state::Writes {
                    landing: Some(state::Landing {
                        before: before.clone().map(Box::new),
                    }),
                    ..writes.clone()
                },
                ..binding(None)
            },
        )?;
        tx.commit()?;
        drop(conn);
        landing::move_folder_if_asked(&self.root);
        // Expiry and rebuild take this same lock. Keep authority stable through
        // the filesystem commit and its binding, not only the preceding check.
        let conn = self.core.conn()?;
        rendering.context.borrow().check(&conn)?;
        let written = self.land_ordered(
            &conn,
            &path,
            |file, _| {
                std::io::Write::write_all(file, &bytes)?;
                if file_item {
                    executable::quarantine(file)?;
                    if self.keeps_permissions() {
                        let _ = executable::set(file, executable::held(item));
                    }
                }
                Ok(())
            },
            |found| found.map(state::hash) == over,
        );
        let written = match written {
            Ok(written) => written,
            Err(error) => {
                let tx = conn.unchecked_transaction()?;
                if taken.is_some() {
                    shown::put_back(&tx, &item.id, record.as_ref())?;
                }
                match &before {
                    Some(before) => rendering.bind(&tx, before)?,
                    None => rendering.unbind(&tx, &want)?,
                }
                tx.commit()?;
                match error {
                    landing::Unlanded::Busy => report.not_written(
                        NotWritten::Busy,
                        &item.id,
                        &want,
                        "a program has it open for writing, so Marfa writes it once that program closes it",
                    ),
                    error => report.not_written(
                        NotWritten::Unwritten,
                        &item.id,
                        &want,
                        format!("the file system refused it: {error}"),
                    ),
                }
                return Ok(PlacementWrite::Refused);
            }
        };
        #[cfg(debug_assertions)]
        if crate::fault::fails(|| "folder-pull-saved-after-landing") {
            use std::io::Write as _;
            let _ = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .and_then(|mut file| file.write_all(b"saved after landing\n"));
        }
        rendering.bind(&conn, &binding(None))?;
        drop(conn);
        self.forget_read(&want);
        if let Some(blob) = bytes_of(item, catalog) {
            rendering.in_place.found(blob);
            rendering.in_place.let_go();
        }
        {
            let conn = self.core.conn()?;
            if journaled_for(&conn, &want, &item.id)? {
                report.revived += 1;
                state::journal_clear(&conn, &want, &item.id)?;
            }
        }
        if let Some(bound) = &bound
            && bound.path != want
        {
            let conn = self.core.conn()?;
            rendering.context.borrow().check(&conn)?;
            if plainly_inside(&self.root_dir, &bound.path) {
                let _ = self.remove_file(&conn, &self.root.join(&bound.path), |found| {
                    state::hash(found) == bound.content_hash
                });
            }
            rendering.unbind(&conn, &bound.path)?;
            state::note_moved_from(&conn, &item.id, &bound.path, item.version)?;
            if journaled_for(&conn, &bound.path, &item.id)? {
                report.revived += 1;
            }
            state::journal_clear(&conn, &bound.path, &bound.item_id)?;
            report.moved += 1;
        }
        report.placed += usize::from(self.place_as_read(entry, &want, withheld)?);
        if let Some(found) = identity::of(&written) {
            let conn = self.core.conn()?;
            rendering.bind(&conn, &binding(Some(found.key())))?;
            if let Some(stat) = stat_metadata(&written) {
                state::set_stats(&conn, &[(want.to_string(), stat)], false)?;
            }
        }
        if bound.is_none() {
            report.written += 1;
        } else {
            report.rewritten += 1;
        }
        if let Some(pick) = rendering.pick {
            pick.settle(&item.id);
            if entry.bound.as_ref().is_some_and(|bound| bound.path == want) {
                pick.rewrote(&item.id, &want);
            }
        }
        Ok(PlacementWrite::Done)
    }

    // folder-files/placement-moved-meanwhile
    fn place_as_read(
        &self,
        entry: &Placing<'_>,
        path: &str,
        withheld: &placement::Withheld,
    ) -> Result<bool> {
        let mut read = entry.placed.borrow_mut();
        let placed = self.core.queueing(|tx| {
            let now = self.placement_in(tx, &entry.item.id)?;
            Ok(placement::placed_path(now.as_ref()) == *read
                && self.place_in(tx, &entry.item.id, path, None, withheld)?)
        })?;
        if placed {
            *read = placement::cleaned(path);
        }
        Ok(placed)
    }

    fn stay(
        &self,
        entry: &Placing<'_>,
        bound: &state::Bound,
        rendering: &Rendering<'_>,
        withheld: &placement::Withheld,
        report: &mut PullReport,
    ) -> Result<PlacementWrite> {
        let Placing { item, want, .. } = entry;
        if bound.writes.deferred_title.is_some() {
            state::bind(
                &*self.core.conn()?,
                &state::Bound {
                    writes: state::Writes {
                        deferred_title: None,
                        ..bound.writes.clone()
                    },
                    ..bound.clone()
                },
            )?;
        }
        if bytes_of(item, rendering.catalog).is_some() {
            self.keep_executable(item, want, &rendering.context.borrow())?;
        }
        report.placed += usize::from(self.place_as_read(entry, want, withheld)?);
        report.unchanged += 1;
        if let Some(pick) = rendering.pick {
            pick.settle(&item.id);
        }
        Ok(PlacementWrite::Done)
    }

    fn move_bound(
        &self,
        bound: &state::Bound,
        entry: &Placing<'_>,
        (rendering, withheld): (&Rendering<'_>, &placement::Withheld),
    ) -> Result<Option<(state::Bound, bool)>> {
        let Placing { item, want, .. } = entry;
        let from = self.root.join(&bound.path);
        let to = self.root.join(want);
        if bound.writes.landing.is_some()
            || !plainly_inside(&self.root_dir, &bound.path)
            || !self
                .read(&from)
                .is_ok_and(|found| state::hash(&found) == bound.content_hash)
        {
            return Ok(None);
        }
        let moved = state::Bound {
            path: want.to_string(),
            ..bound.clone()
        };
        // Bound before the rename, as a write is, so a crash in between
        // leaves the path bound as it was.
        let conn = self.core.conn()?;
        rendering.context.borrow().check(&conn)?;
        refuse_unless_held(&conn, &item.id)?;
        let before = state::bound_at(&conn, want)?;
        rendering.bind(
            &conn,
            &state::Bound {
                writes: state::Writes {
                    landing: Some(state::Landing {
                        before: before.clone().map(Box::new),
                    }),
                    ..moved.writes.clone()
                },
                ..moved.clone()
            },
        )?;
        drop(conn);
        // Queued before the rename, so a crash after it leaves the placement
        // where the file is going, and the next pull finishes the move rather
        // than moving it back.
        let placed = self.place_as_read(entry, want, withheld)?;
        landing::move_folder_if_asked(&self.root);
        let renamed = self.inside(to.parent()).and_then(|()| {
            let (from_dir, from_name) = self.location(&from, false)?;
            let (to_dir, to_name) = self.location(&to, true)?;
            landing::save_meanwhile(&from_dir, Path::new(&from_name));
            landing::rename_new_at(
                &from_dir,
                Path::new(&from_name),
                &to_dir,
                Path::new(&to_name),
            )
        });
        let conn = self.core.conn()?;
        if renamed.is_err() {
            match &before {
                Some(before) => rendering.bind(&conn, before)?,
                None => rendering.unbind(&conn, want)?,
            }
            drop(conn);
            if placed {
                self.place_as_read(entry, &bound.path, withheld)?;
                if let Ok(mut refused) = self.refused_renames.lock() {
                    refused.insert(item.id.clone(), (bound.path.clone(), want.to_string()));
                }
            }
            return Ok(None);
        }
        landing::crash_if_named(&to, "crash-after-move-rename");
        let swap = conn.unchecked_transaction()?;
        rendering.bind(&swap, &moved)?;
        rendering.unbind(&swap, &bound.path)?;
        state::journal_clear(&swap, &bound.path, &bound.item_id)?;
        state::journal_clear(&swap, want, &item.id)?;
        state::note_moved_from(&swap, &item.id, &bound.path, item.version)?;
        landing::refuse_move_record(&to)?;
        swap.commit()?;
        Ok(Some((moved, placed)))
    }

    fn document_hosts<'a>(
        &self,
        work: &'a [(Item, bool)],
        withheld: &placement::Withheld,
        settings: &Settings,
        catalog: &Catalog,
        renaming: &Renaming<'_>,
    ) -> Result<Vec<(&'a Item, String)>> {
        let mut hosts = Vec::new();
        for (item, _) in work {
            if item.version == 0 || bytes_of(item, catalog).is_some() {
                continue;
            }
            let (bound, carried) = {
                let conn = self.core.conn()?;
                (
                    state::bound_to_item(&conn, &item.id)?,
                    state::carried(&conn, &item.id)?,
                )
            };
            // Its attachments stay where its file showed them.
            if let Some(record) = carried {
                hosts.push((item, record.home));
                continue;
            }
            let placed = self.placement(&item.id)?;
            if let Some(path) = self.path_for(
                item,
                placed.as_ref(),
                bound.as_ref(),
                withheld,
                settings,
                catalog,
                renaming,
            ) {
                hosts.push((item, path));
            }
        }
        Ok(hosts)
    }

    fn report_unread(
        &self,
        hosts: &[(&Item, String)],
        unread: &HashMap<String, String>,
        embedded: &mut super::embeds::Embedded,
    ) -> Result<()> {
        for (host, path) in hosts {
            for edge in self.core.edges_to(&host.id)? {
                if let Some(error) = unread.get(&edge.from_id)
                    && edge.edge_type == ATTACHMENT_EDGE
                {
                    embedded.reports.push(Flagged {
                        path: path.clone(),
                        flag: "attachment",
                        reason: format!(
                            "its attached file {} cannot be read ({error}); it is written once it can be read",
                            edge.from_id
                        ),
                        item: Some(edge.from_id),
                        over_limit: false,
                    });
                }
            }
        }
        Ok(())
    }

    pub(super) fn written_with_documents(
        &self,
        settings: &Settings,
        members: &HashSet<String>,
        missing: &[String],
    ) -> Result<HashSet<String>> {
        let lists = settings.lists()?;
        let missing: HashSet<&str> = missing.iter().map(String::as_str).collect();
        let (catalog, bound) = {
            let conn = self.core.conn()?;
            let bound: HashSet<String> = state::bound_paths(&conn)?
                .into_iter()
                .filter(|(path, _)| !missing.contains(path.as_str()))
                .map(|(_, item_id)| item_id)
                .collect();
            (crate::catalog::load(&conn)?, bound)
        };
        let mut documents: Vec<String> = self
            .core
            .edges_of_type(ATTACHMENT_EDGE)?
            .into_iter()
            .map(|edge| edge.to_id)
            .chain(
                self.core
                    .edges_of_type(super::LINK_EDGE)?
                    .into_iter()
                    .map(|edge| edge.from_id),
            )
            .filter(|id| members.contains(id) || bound.contains(id))
            .collect();
        documents.sort_unstable();
        documents.dedup();
        let work: Vec<(Item, bool)> = crate::store::items_by_ids(&*self.core.conn()?, &documents)?
            .into_iter()
            .filter(|item| members.contains(&item.id) || settings.holds_state(item.state))
            .map(|item| (item, false))
            .collect();
        let renaming = Renaming {
            reserved: self.placed_here()?,
            lists: &lists,
        };
        let withheld = self.withheld()?;
        let hosts = self.document_hosts(&work, &withheld, settings, &catalog, &renaming)?;
        let embedded = self.embedded(&hosts, members, &catalog, renaming.lists)?;
        Ok(embedded.at.into_keys().collect())
    }

    fn remove_departed(
        &self,
        members: &HashSet<String>,
        settings: &Settings,
        lists: &Lists,
        (refused, unasked): (&HashSet<String>, &HashSet<String>),
        rendering: &Rendering<'_>,
        report: &mut PullReport,
    ) -> Result<()> {
        let mut context = crate::reach::Context::capture(&*self.core.conn()?)?;
        let (bound, of, mut waiting) = {
            let conn = self.core.conn()?;
            let paused = state::unanswered(&conn, state::Removal::Pull)?;
            (
                state::every_bound(&conn)?,
                state::bound_count(&conn)?,
                paused.into_iter().collect::<BTreeSet<String>>(),
            )
        };
        // folder-guards/removal-pause-stands, folder-guards/removal-pause-joins
        let paths: HashSet<&str> = bound.iter().map(|row| row.path.as_str()).collect();
        waiting.retain(|path| paths.contains(path.as_str()));
        let mut going: Vec<state::Bound> = Vec::new();
        for row in bound {
            if refused.contains(&marfa_rules::names::folded(&row.path))
                || unasked.contains(&row.item_id)
                || rendering.pick.is_some_and(|pick| pick.leaves(&row.item_id))
            {
                continue;
            }
            match self.departing(&row, members, settings, lists)? {
                Departing::No => {
                    waiting.remove(&row.path);
                }
                Departing::Absent => {}
                Departing::Kept => match self.found_departed(&row, rendering)? {
                    Some(found) => going.push(found),
                    None => {
                        report.kept += 1;
                        // An edit that waits can be sent with nobody asked, and its file then go.
                        if self.untaken_edit(&row)? != Some(EDIT_WAITS) {
                            waiting.remove(&row.path);
                        }
                    }
                },
                Departing::Unread(reason) => report.not_written(
                    NotWritten::Unwritten,
                    &row.item_id,
                    &row.path,
                    format!("the file could not be read to tell whether it changed: {reason}"),
                ),
                Departing::Yes => going.push(row),
                // folder-guards/restore-interrupted-released, folder-files/missing-file-held-write-back-released: nothing to take away, so the threshold does not count it.
                Departing::Unwritten => {
                    report.ended += self.end_placement(&row.item_id, &row.path)?;
                    let conn = self.core.conn()?;
                    context.check(&conn)?;
                    state::journal_clear(&conn, &row.path, &row.item_id)?;
                    context.change_pins(&conn, || state::unbind(&conn, &row.path))?;
                    waiting.remove(&row.path);
                }
            }
        }
        if !waiting.is_empty() || settings.removal_threshold.exceeded(going.len(), of) {
            waiting.extend(going.iter().map(|row| row.path.clone()));
        }
        let paused: Vec<String> = waiting.into_iter().collect();
        state::set_paused(&*self.core.conn()?, state::Removal::Pull, &paused)?;
        report.paused = paused.len();
        if !paused.is_empty() {
            return Ok(());
        }
        let carried = state::every_carried(&*self.core.conn()?)?;
        for record in carried {
            if rendering
                .pick
                .is_some_and(|pick| pick.leaves(record.item_id()))
            {
                continue;
            }
            self.end_departed(&record, members, settings, &mut context, report)?;
        }
        for row in going {
            context.check(&*self.core.conn()?)?;
            let purged = crate::store::purged(&*self.core.conn()?, &row.item_id)?;
            match self.take_away(&row, &mut context)? {
                TakenAway::Ended(ended) => {
                    report.removed += 1;
                    report.purged += usize::from(purged);
                    report.ended += ended;
                }
                TakenAway::Kept => report.kept += 1,
                TakenAway::Refused(reason) | TakenAway::Held(reason) => report.not_written(
                    NotWritten::Unwritten,
                    &row.item_id,
                    &row.path,
                    format!("Marfa left the file rather than remove it: {reason}"),
                ),
                TakenAway::Busy(_) => report.not_written(
                    NotWritten::Busy,
                    &row.item_id,
                    &row.path,
                    "a program has it open for writing, so Marfa removes it once that program closes it",
                ),
            }
        }
        Ok(())
    }

    // The file that carries an item that left the folder is the person's, and stays.
    fn end_departed(
        &self,
        record: &state::Carried,
        members: &HashSet<String>,
        settings: &Settings,
        context: &mut crate::reach::Context,
        report: &mut PullReport,
    ) -> Result<()> {
        let item_id = record.item_id();
        let departing =
            || self.departing_from(record.record(), record.carrier(), members, settings);
        // Where the folder places the item ends with it; any other write is the person's.
        let unanswered = || -> Result<bool> {
            let conn = self.core.conn()?;
            Ok(crate::store::waiting_writes_for_item(&conn, item_id)?
                .iter()
                .any(|write| write.to_id.as_deref() != Some(self.folder.as_str())))
        };
        match departing()? {
            Departing::No | Departing::Absent | Departing::Unwritten => return Ok(()),
            Departing::Kept => {
                report.kept += 1;
                return Ok(());
            }
            Departing::Unread(reason) => {
                report.not_written(
                    NotWritten::Unwritten,
                    item_id,
                    &record.home,
                    format!(
                        "its file, now {}, could not be read to tell whether it changed: {reason}",
                        record.carrier()
                    ),
                );
                return Ok(());
            }
            Departing::Yes => {}
        }
        report.kept += 1;
        if unanswered()? {
            return Ok(());
        }
        context.check(&*self.core.conn()?)?;
        // Before the record goes, so a failure leaves it for the next pull.
        let ended = self.end_placement(item_id, &record.home)?;
        if !matches!(departing()?, Departing::Yes) || unanswered()? {
            return Ok(());
        }
        let conn = self.core.conn()?;
        context.check(&conn)?;
        let tx = conn.unchecked_transaction()?;
        if state::carried(&tx, item_id)?.as_ref() != Some(record) {
            return Ok(());
        }
        context.change_pins(&tx, || state::end_carried(&tx, item_id))?;
        tx.commit()?;
        report.ended += ended;
        Ok(())
    }

    fn new_outside_state(&self) -> Result<Vec<String>> {
        let settings = self.settings()?;
        let conn = self.core.conn()?;
        let recorded = state::new_outside_state(&conn)?;
        if recorded.is_empty() {
            return Ok(recorded);
        }
        let held = crate::store::items_by_ids(&conn, &recorded)?;
        let mut kept = Vec::new();
        for id in &recorded {
            let stays = match held.iter().find(|item| item.id == *id) {
                Some(item) => {
                    matches!(item.state, ItemState::Active | ItemState::Archived)
                        && (!settings.holds_state(item.state)
                            || crate::store::item_waits(&conn, id)?)
                }
                None => !crate::store::purged(&conn, id)?,
            };
            if stays && state::item_in_folder(&conn, id)? {
                kept.push(id.clone());
            }
        }
        if kept.len() != recorded.len() {
            state::set_new_outside_state(&conn, &kept)?;
        }
        Ok(kept)
    }

    fn new_outside_waits(&self, item_id: &str) -> Result<bool> {
        let conn = self.core.conn()?;
        Ok(state::new_outside_state(&conn)?
            .iter()
            .any(|id| id == item_id)
            && crate::store::item_waits(&conn, item_id)?)
    }

    pub(super) fn departing(
        &self,
        row: &state::Bound,
        members: &HashSet<String>,
        settings: &Settings,
        lists: &Lists,
    ) -> Result<Departing> {
        if !self.writes_at(lists, &row.path) {
            return Ok(Departing::No);
        }
        let departing = self.departing_from(row, &row.path, members, settings)?;
        Ok(match departing {
            Departing::Yes if self.untaken_edit(row)?.is_some() => Departing::Kept,
            departing => departing,
        })
    }

    // A pull renders an unsent edit into the file it writes, so a file with the folder's own bytes can hold text the server never took.
    pub(super) fn untaken_edit(&self, row: &state::Bound) -> Result<Option<&'static str>> {
        const MENDING: &str = "an edit of it was held or refused, and mending that is the person's";
        let conn = self.core.conn()?;
        if row.holds_refusal() || lines::text_held(&conn, row)? {
            return Ok(Some(MENDING));
        }
        if row.untaken() {
            return Ok(Some(EDIT_WAITS));
        }
        for queued in row.writes.queued.iter().filter(|queued| !queued.default) {
            let verdict = crate::store::queued_write(&conn, &queued.id)?.map(|row| row.verdict);
            match verdict {
                Some(None | Some(Verdict::Blocked | Verdict::Dead)) => {
                    return Ok(Some(EDIT_WAITS));
                }
                Some(Some(Verdict::Refused)) => return Ok(Some(MENDING)),
                Some(Some(Verdict::Accepted | Verdict::Merged | Verdict::Conflicted)) | None => {}
            }
        }
        Ok(None)
    }

    fn departing_from(
        &self,
        row: &state::Bound,
        path: &str,
        members: &HashSet<String>,
        settings: &Settings,
    ) -> Result<Departing> {
        if members.contains(&row.item_id) {
            return Ok(Departing::No);
        }
        let held = {
            let conn = self.core.conn()?;
            crate::store::items_by_ids(&conn, std::slice::from_ref(&row.item_id))?.pop()
        };
        match held {
            None if !crate::store::purged(&*self.core.conn()?, &row.item_id)? => {
                return Ok(Departing::No);
            }
            Some(item)
                if settings.holds_state(item.state)
                    && (row.blob.is_none()
                        || !self.left_with_its_documents(&item.id, settings)?) =>
            {
                return Ok(Departing::No);
            }
            Some(item)
                if matches!(item.state, ItemState::Active | ItemState::Archived)
                    && state::new_outside_state(&*self.core.conn()?)?.contains(&item.id) =>
            {
                return Ok(Departing::No);
            }
            _ => {}
        }
        Ok(match self.read(self.root.join(path)) {
            Ok(found) if row.written_hash.as_deref() != Some(state::hash(&found).as_str()) => {
                Departing::Kept
            }
            Ok(found) if misread(row, &found) => Departing::Kept,
            Ok(_) => Departing::Yes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound || beyond_a_link(&error) => {
                if row.content_hash == super::removal::PUT_BACK {
                    Departing::Unwritten
                } else {
                    Departing::Absent
                }
            }
            Err(error) => Departing::Unread(error.to_string()),
        })
    }

    fn left_with_its_documents(&self, item_id: &str, settings: &Settings) -> Result<bool> {
        let documents: Vec<String> = self
            .core
            .edges_from(item_id)?
            .into_iter()
            .filter(|edge| edge.edge_type == ATTACHMENT_EDGE)
            .map(|edge| edge.to_id)
            .collect();
        if documents.is_empty() {
            return Ok(false);
        }
        let conn = self.core.conn()?;
        let held = crate::store::items_by_ids(&conn, &documents)?;
        for document in &documents {
            let gone = match held.iter().find(|item| &item.id == document) {
                Some(item) => !settings.holds_state(item.state),
                None => crate::store::purged(&conn, document)?,
            };
            if !gone {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(super) fn take_away(
        &self,
        row: &state::Bound,
        context: &mut crate::reach::Context,
    ) -> Result<TakenAway> {
        if !plainly_inside(&self.root_dir, &row.path) {
            return Ok(TakenAway::Refused(NOT_INSIDE.into()));
        }
        if let Some(why) = super::descent::unasked(&*self.core.conn()?, &row.item_id)? {
            return Ok(TakenAway::Held(why.into()));
        }
        let ended = self.end_placement(&row.item_id, &row.path)?;
        #[cfg(debug_assertions)]
        crate::fault::hold(|| "folder-take-away-ended");
        let conn = self.core.conn()?;
        context.check(&conn)?;
        let path = self.root.join(&row.path);
        match self.removal_file(&path) {
            Ok(Some(file)) => {
                if let Some(why) = self.removal_unsettled(&conn, &row.path)? {
                    return Ok(TakenAway::Held(why));
                }
                let metadata = Metadata::of(&file).map_err(|error| {
                    CoreError::Store(format!("cannot look at {}: {error}", path.display()))
                })?;
                let taken = state::Taken {
                    item_id: row.item_id.clone(),
                    at: landing::identity(&metadata),
                    born: identity::born(&metadata),
                };
                state::set_taken(&conn, &row.path, &taken)?;
                #[cfg(debug_assertions)]
                {
                    crate::fault::hold(|| "folder-take-away-recorded");
                    crate::fault::gate("gate-folder-take-away-recorded");
                }
                landing::stop_if_asked(&path, "crash-before-take-away");
                let still =
                    |found: &[u8]| row.written_hash.as_deref() == Some(state::hash(found).as_str());
                let removed = self.remove_file(&conn, &path, still);
                let kept = match &removed {
                    Ok(true) => None,
                    Ok(false) => Some(TakenAway::Kept),
                    Err(error) if error.kind() == std::io::ErrorKind::Unsupported => {
                        Some(TakenAway::Refused(error.to_string()))
                    }
                    Err(error) if landing::is_busy(error) => {
                        Some(TakenAway::Busy(error.to_string()))
                    }
                    Err(error) if beyond_a_link(error) => {
                        Some(TakenAway::Refused(NOT_INSIDE.into()))
                    }
                    Err(error) => {
                        return Err(CoreError::Store(format!(
                            "cannot remove {}: {error}",
                            path.display()
                        )));
                    }
                };
                if let Some(kept) = kept {
                    // `file` stays open until here, so no other file can reuse its inode.
                    match self.file_identity(&path) {
                        Ok(Some(found)) if found == landing::identity(&metadata) => {
                            state::clear_taken(&conn, &row.path)?;
                            return Ok(kept);
                        }
                        Ok(Some(_)) => {
                            return Ok(TakenAway::Held(held_removal(ANOTHER)));
                        }
                        Ok(None) => return Ok(TakenAway::Held(held_removal(NOT_A_FILE))),
                        Err(error)
                            if error.kind() == std::io::ErrorKind::NotFound
                                && matches!(removed, Ok(false)) => {}
                        _ => return Ok(kept),
                    }
                }
                drop(file);
                landing::stop_if_asked(&path, "crash-after-take-away");
            }
            Ok(None) => {
                return Ok(TakenAway::Refused(
                    "it is no longer a file: something else is at its path".into(),
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) if beyond_a_link(&error) => {
                return Ok(TakenAway::Refused(NOT_INSIDE.into()));
            }
            Err(error) => {
                return Err(CoreError::Store(format!(
                    "cannot look at {}: {error}",
                    path.display()
                )));
            }
        }
        let tx = conn.unchecked_transaction()?;
        context.change_pins(&tx, || state::unbind(&tx, &row.path))?;
        state::journal_clear(&tx, &row.path, &row.item_id)?;
        tx.commit()?;
        Ok(TakenAway::Ended(ended))
    }

    const UNTOLD: &str =
        "Marfa cannot tell whether the file at its path is the one it was removing";

    pub(super) fn taken_now(&self, path: &str, taken: &state::Taken) -> TakenNow {
        let path = self.root.join(path);
        match self.removal_file(&path) {
            Ok(Some(file)) => self
                .still_the_file(&path, file, taken)
                .unwrap_or_else(|error| {
                    TakenNow::Unsure(format!("Marfa cannot look at it: {error}"))
                }),
            Ok(None) => TakenNow::Unsure(NOT_A_FILE.into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => TakenNow::Absent,
            Err(error) if beyond_a_link(&error) => TakenNow::Unsure(LINKED.into()),
            Err(error) => TakenNow::Unsure(format!("Marfa cannot look at it: {error}")),
        }
    }

    // A second removal would record whatever file is at the path now as the one it takes.
    fn removal_unsettled(&self, conn: &rusqlite::Connection, path: &str) -> Result<Option<String>> {
        Ok(match state::taken_at(conn, path)? {
            None => None,
            Some(None) => Some(held_removal(UNREAD)),
            Some(Some(record)) => match state::bound_at(conn, path)? {
                Some(bound) if bound.item_id == record.item_id => {
                    match self.taken_now(path, &record) {
                        TakenNow::Present => None,
                        TakenNow::Absent => Some(held_removal(Self::UNTOLD)),
                        TakenNow::Unsure(why) => Some(held_removal(&why)),
                    }
                }
                _ => None,
            },
        })
    }

    fn removal_file(&self, path: &Path) -> std::io::Result<Option<std::fs::File>> {
        let (directory, name) = self.location(path, false)?;
        let name = Path::new(&name);
        if directory.entry_kind(name)? != crate::directory::FileType::RegularFile {
            return Ok(None);
        }
        directory.capture_file(name).map(Some)
    }

    fn still_the_file(
        &self,
        path: &Path,
        file: std::fs::File,
        taken: &state::Taken,
    ) -> std::io::Result<TakenNow> {
        let metadata = Metadata::of(&file)?;
        let another = || TakenNow::Unsure(ANOTHER.into());
        if !super::same_directory(
            landing::identity(&metadata),
            taken.at,
            super::device(&self.root_dir),
        ) {
            return Ok(another());
        }
        // Some file systems reuse an inode number at once, so only a birth time proves the file.
        let born = identity::born(&metadata);
        if !super::same_birth(taken.born, born) {
            return Ok(match (taken.born.filter(|birth| *birth > 0), born) {
                (Some(_), Some(_)) => another(),
                _ => TakenNow::Unsure(Self::UNTOLD.into()),
            });
        }
        if !super::same_file(&metadata, &self.metadata(path)?) {
            return Ok(TakenNow::Unsure(Self::UNTOLD.into()));
        }
        Ok(TakenNow::Present)
    }

    fn file_identity(&self, path: &Path) -> std::io::Result<Option<(u64, u64)>> {
        let (directory, name) = self.location(path, false)?;
        let name = Path::new(&name);
        match directory.entry_kind(name)? {
            crate::directory::FileType::RegularFile => directory.entry_identity(name).map(Some),
            _ => Ok(None),
        }
    }

    pub(super) fn settle_taken(
        &self,
        met: impl FnOnce() -> Option<super::Met>,
    ) -> Result<Removing<String>> {
        let taken = state::taken(&*self.core.conn()?)?;
        let mut unsettled = Removing::default();
        if taken.is_empty() {
            return Ok(unsettled);
        }
        let met = met();
        let met = met.as_ref();
        if let Some(gone) = self.root_gone() {
            for (path, _) in taken {
                unsettled.insert(&path, held_removal(&gone));
            }
            return Ok(unsettled);
        }
        for (path, record) in taken {
            let conn = self.core.conn()?;
            let tx = conn.unchecked_transaction()?;
            match self.taken_settles(&tx, &path, record.as_ref(), met)? {
                Settles::Clear => {}
                Settles::End(item_id) => {
                    state::unbind(&tx, &path)?;
                    state::journal_clear(&tx, &path, &item_id)?;
                }
                Settles::Held(why) => {
                    unsettled.insert(&path, why);
                    continue;
                }
            }
            state::clear_taken(&tx, &path)?;
            tx.commit()?;
        }
        Ok(unsettled)
    }

    pub(super) fn taken_unsettled(
        &self,
        met: impl FnOnce() -> Option<super::Met>,
    ) -> Result<Removing<Option<String>>> {
        let taken = state::taken(&*self.core.conn()?)?;
        if taken.is_empty() {
            return Ok(Removing::default());
        }
        let met = met();
        let met = met.as_ref();
        let gone = self.root_gone();
        let conn = self.core.conn()?;
        let mut unsettled = Removing::default();
        for (path, record) in taken {
            if let Some(gone) = &gone {
                unsettled.insert(&path, Some(held_removal(gone)));
                continue;
            }
            match self.taken_settles(&conn, &path, record.as_ref(), met)? {
                Settles::Clear => {}
                Settles::End(_) => {
                    unsettled.insert(&path, None);
                }
                Settles::Held(why) => {
                    unsettled.insert(&path, Some(why));
                }
            }
        }
        Ok(unsettled)
    }

    fn taken_settles(
        &self,
        conn: &rusqlite::Connection,
        path: &str,
        record: Option<&state::Taken>,
        met: Option<&super::Met>,
    ) -> Result<Settles> {
        let Some(bound) = state::bound_at(conn, path)?
            .filter(|bound| record.is_none_or(|record| record.item_id == bound.item_id))
        else {
            return Ok(Settles::Clear);
        };
        let empty = || -> Result<Settles> {
            if withdrawn_from(conn, path)? {
                return Ok(Settles::Held(WITHDRAWN.into()));
            }
            // Held only for a file the claim would move the binding to, so the hold always settles.
            let moved =
                |met: &super::Met| bound.identity.as_deref().is_some_and(|key| met.holds(key));
            Ok(match met {
                None => Settles::Held(UNWALKED.into()),
                Some(met) if moved(met) => Settles::Held(MOVED.into()),
                Some(_) => Settles::End(bound.item_id.clone()),
            })
        };
        let Some(record) = record else {
            return match self.removal_file(&self.root.join(path)) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => empty(),
                Err(error) if beyond_a_link(&error) => Ok(Settles::Held(held_removal(LINKED))),
                Err(error) => Ok(Settles::Held(held_removal(&format!(
                    "Marfa cannot look at it: {error}"
                )))),
                Ok(_) => Ok(Settles::Held(held_removal(UNREAD))),
            };
        };
        match self.taken_now(path, record) {
            TakenNow::Present => Ok(Settles::Clear),
            TakenNow::Absent => empty(),
            TakenNow::Unsure(why) => Ok(Settles::Held(held_removal(&why))),
        }
    }

    pub(super) fn changed_while_missing(
        &self,
        item: &Item,
        bound: &state::Bound,
        basis: Basis<'_>,
    ) -> Result<bool> {
        // folder-files/unproven-held: a held file's removal is never sent.
        if bound.unproven() {
            return Ok(true);
        }
        match bytes_of(item, basis.0) {
            Some(blob) if bound.agreed_blob(blob) == Some(true) => Ok(false),
            _ => Ok(!self.deleted_as_agreed(item, bound, basis)?),
        }
    }

    fn deleted_as_agreed(
        &self,
        item: &Item,
        bound: &state::Bound,
        (catalog, edge_types, names): Basis<'_>,
    ) -> Result<bool> {
        if self.is_file(self.root.join(&bound.path))
            || !journaled_for(&*self.core.conn()?, &bound.path, &item.id)?
        {
            return Ok(false);
        }
        if bytes_of(item, catalog).is_some() {
            let known = bound.bases.last_known().map(super::basing::bytes_known_at);
            return Ok(bound.writes.refused_edit()
                && known == Some(item.version)
                && !self.another_write_waits(item, bound)?);
        }
        let line = match carries_frontmatter(Path::new(&bound.path)) {
            true => match bound
                .presentation
                .as_ref()
                .and_then(|agreed| line_of(agreed.front()))
            {
                Some(line) => Some(line),
                None => shown::shown(&*self.core.conn()?, &item.id)?
                    .and_then(|shown| shown.tags)
                    .map(|tags| tags.line()),
            },
            false => None,
        };
        let previous = bound
            .presentation
            .as_ref()
            .map(document::Presentation::document);
        let rendered = self.render(
            item,
            &bound.path,
            line,
            catalog,
            edge_types,
            (names, previous.as_ref(), &bound.lines),
        )?;
        let Ok(text) = rendered.text else {
            return Ok(false);
        };
        let presented = if carries_frontmatter(Path::new(&bound.path)) {
            document::read(&text)
        } else {
            document::read_body(&text)
        };
        let Some(agreed) = &bound.presentation else {
            return Ok(false);
        };
        let presented = [
            fields::ID_FIELD,
            fields::VERSION_FIELD,
            fields::TYPE_FIELD,
            fields::TIER_FIELD,
        ]
        .into_iter()
        .filter(|field| !agreed.front().contains_key(*field))
        .fold(presented.presentation(), |presented, field| {
            presented.with(field, None)
        });
        let agreed = self.untaken_set_aside(agreed, &presented, item, bound, line, edge_types)?;
        let shown = (&rendered.links[..], &rendered.lines[..]);
        let agreed = renamed_lines_set_aside(agreed, &presented, bound, shown, edge_types);
        Ok(agreed.agrees(&presented, edge_types))
    }

    fn untaken_set_aside(
        &self,
        agreed: &document::Presentation,
        presented: &document::Presentation,
        item: &Item,
        bound: &state::Bound,
        line: Option<i64>,
        edge_types: &EdgeTypes,
    ) -> Result<document::Presentation> {
        if bound.held.is_none() && !bound.holds_refusal() {
            return Ok(agreed.clone());
        }
        let mut set_aside = agreed.clone();
        if line == Some(item.version) && !self.another_write_waits(item, bound)? {
            set_aside = set_aside.with_body(presented.body());
            let named: std::collections::BTreeSet<&String> = agreed
                .front()
                .keys()
                .chain(presented.front().keys())
                .collect();
            for field in named {
                if field != fields::TAGS_FIELD
                    && field != fields::STATE_FIELD
                    && !edge_types.is_name(field)
                {
                    set_aside = set_aside.with(field, presented.front().get(field).cloned());
                }
            }
        }
        for line in &state::Field::OWN {
            if bound.writes.refuses(line) {
                let held = presented.front().get(line.name()).cloned();
                set_aside = set_aside.with(line.name(), held);
            }
        }
        let refused_state =
            bound
                .writes
                .refused
                .iter()
                .rev()
                .find_map(|refused| match refused.change {
                    state::Change::State(shown) => Some(shown),
                    _ => None,
                });
        if let Some(shown) = refused_state
            && shown_state(agreed.front()) == Some(shown)
        {
            let undone = (shown == ItemState::Active)
                .then(|| Value::String(ItemState::Archived.as_str().into()));
            set_aside = set_aside.with(fields::STATE_FIELD, undone);
        }
        let refused_tags: Vec<(&String, bool)> = bound
            .writes
            .refused
            .iter()
            .filter_map(|refused| match &refused.change {
                state::Change::AddTag(tag) => Some((tag, false)),
                state::Change::RemoveTag(tag) => Some((tag, true)),
                _ => None,
            })
            .collect();
        let shown = agreed
            .front()
            .get(fields::TAGS_FIELD)
            .map_or(Ok(Vec::new()), fields::tags_of);
        if let (false, Ok(mut tags)) = (refused_tags.is_empty(), shown) {
            for (tag, restored) in refused_tags {
                tags.retain(|held| held != tag);
                if restored {
                    tags.push(tag.clone());
                }
            }
            let tags = (!tags.is_empty())
                .then(|| Value::Array(tags.into_iter().map(Value::String).collect()));
            set_aside = set_aside.with(fields::TAGS_FIELD, tags);
        }
        self.untaken_lines_set_aside(&set_aside, presented, item, bound, edge_types)
    }

    fn another_write_waits(&self, item: &Item, bound: &state::Bound) -> Result<bool> {
        let waiting = crate::store::waiting_writes_for_item(&*self.core.conn()?, &item.id)?;
        Ok(waiting.iter().any(|write| {
            !bound
                .writes
                .queued
                .iter()
                .any(|queued| queued.id == write.id)
        }))
    }

    fn untaken_lines_set_aside(
        &self,
        agreed: &document::Presentation,
        presented: &document::Presentation,
        item: &Item,
        bound: &state::Bound,
        edge_types: &EdgeTypes,
    ) -> Result<document::Presentation> {
        let named_in = |value: Option<&Value>| -> Option<HashSet<String>> {
            let Some(value) = value else {
                return Some(HashSet::new());
            };
            super::edge_types::typed(value).ok().map(|targets| {
                targets
                    .iter()
                    .map(|target| marfa_rules::names::folded(&target.raw))
                    .collect()
            })
        };
        let edges = self.edges_at(&item.id)?;
        let mut set_aside = agreed.clone();
        for (field, value) in agreed.front() {
            let Some((edge_type, end)) = edge_types.named(field) else {
                continue;
            };
            let shown = presented.front().get(field);
            let (Some(showed), Some(shows)) = (named_in(Some(value)), named_in(shown)) else {
                continue;
            };
            if !shows.is_subset(&showed) {
                continue;
            }
            let kept = bound
                .lines
                .iter()
                .filter(|line| line.edge_type == edge_type.id && line.end == end)
                .all(|line| {
                    edges.iter().any(|edge| {
                        edge.edge_type == edge_type.id
                            && match end {
                                marfa_rules::catalog::End::From => {
                                    edge.from_id == item.id && edge.to_id == line.other
                                }
                                marfa_rules::catalog::End::To => {
                                    edge.to_id == item.id && edge.from_id == line.other
                                }
                            }
                    })
                });
            if kept {
                set_aside = set_aside.with(field, shown.cloned());
            }
        }
        Ok(set_aside)
    }

    fn found_departed(
        &self,
        row: &state::Bound,
        rendering: &Rendering<'_>,
    ) -> Result<Option<state::Bound>> {
        if self.untaken_edit(row)?.is_some() {
            return Ok(None);
        }
        let held = {
            let conn = self.core.conn()?;
            crate::store::items_by_ids(&conn, std::slice::from_ref(&row.item_id))?.pop()
        };
        match held {
            Some(item) => self.found_as_written(&item, row, Found::Departed, rendering),
            None => Ok(None),
        }
    }

    fn found_as_written(
        &self,
        item: &Item,
        bound: &state::Bound,
        found: Found<'_>,
        rendering: &Rendering<'_>,
    ) -> Result<Option<state::Bound>> {
        let document = carries_frontmatter(Path::new(&bound.path));
        if bound.written_hash.as_deref() == Some(bound.content_hash.as_str())
            || !bound.writes.queued.is_empty()
            || lines::text_held(&*self.core.conn()?, bound)?
        {
            return Ok(None);
        }
        let record = shown::shown(&*self.core.conn()?, &item.id)?;
        // folder-documents/old-buffer-tags: a file found as written proves no tag line a record already holds.
        if document && record.as_ref().is_some_and(|record| record.tags.is_some()) {
            return Ok(None);
        }
        let Ok(bytes) = self.read(self.root.join(&bound.path)) else {
            return Ok(None);
        };
        if state::hash(&bytes) != bound.content_hash {
            return Ok(None);
        }
        let typed = if document {
            let Ok(text) = std::str::from_utf8(&bytes) else {
                return Ok(None);
            };
            let typed = document::read(text);
            if typed.holds_unread_text()
                || typed.front.iter().any(|(name, value)| {
                    value.is_null() && item.properties.get(name) != Some(&Value::Null)
                })
            {
                return Ok(None);
            }
            Some(typed)
        } else {
            None
        };
        let line = if let Found::InPlace(rendered) = found
            && rendered == bound.content_hash
        {
            item.version
        } else if let Some(typed) = &typed
            && let Some(line) = line_of(&typed.front).filter(|line| *line < item.version)
            && let Some(shown) = match found {
                Found::InPlace(_) => Some(std::borrow::Cow::Borrowed(item)),
                Found::Departed => shown_state(&typed.front).map(|state| {
                    std::borrow::Cow::Owned(Item {
                        state,
                        ..item.clone()
                    })
                }),
            }
            && self
                .render(
                    &shown,
                    &bound.path,
                    Some(line),
                    rendering.catalog,
                    rendering.edge_types,
                    (rendering.names, Some(typed), &bound.lines),
                )?
                .text
                .is_ok_and(|text| state::hash(text.as_bytes()) == bound.content_hash)
        {
            line
        } else {
            return Ok(None);
        };
        rendering.context.borrow().check(&*self.core.conn()?)?;
        let apart = basing::laid_over(
            &*self.core.conn()?,
            item,
            (&bound.path, &bound.bases, bound.presentation.as_ref()),
            (rendering.catalog, rendering.edge_types),
        )?;
        let mut bases = bound.bases.clone();
        bases.add_written(
            Generation {
                bytes: Some(bound.content_hash.clone()),
                read_back: true,
                apart,
                ..Generation::written(
                    line,
                    bases::print_at(&*self.core.conn()?, &item.id, line)?,
                    document.then_some(line),
                )
            },
            Since::Nothing,
        );
        let recorded = state::Bound {
            written_hash: Some(bound.content_hash.clone()),
            bases,
            ..bound.clone()
        };
        let conn = self.core.conn()?;
        let tx = conn.unchecked_transaction()?;
        if document {
            shown::keep(
                &tx,
                &item.id,
                &shown::Shown {
                    tags: Some(shown::TagRecord::first(
                        record
                            .as_ref()
                            .and_then(shown::Shown::floor)
                            .or_else(|| shown::carried(bound, None)),
                        line,
                        fields::Own::of(item),
                    )),
                    ..record.unwrap_or_default()
                },
            )?;
        }
        state::bind(&tx, &recorded)?;
        tx.commit()?;
        Ok(Some(recorded))
    }

    /// folder-documents/version-only-pull: the version a file left as it is now stands for.
    fn left_in_place(
        &self,
        item: &Item,
        bound: &state::Bound,
        rendered: &str,
        types: (&Catalog, &EdgeTypes),
    ) -> Result<Option<state::Bound>> {
        let line = if !carries_frontmatter(Path::new(&bound.path)) {
            None
        } else if bound.content_hash == rendered {
            Some(item.version)
        } else {
            bound
                .presentation
                .as_ref()
                .and_then(|shown| line_of(shown.front()))
        };
        let conn = self.core.conn()?;
        let print = bases::print_at(&conn, &item.id, item.version)?;
        if lines::text_held(&conn, bound)?
            || bound.bases.last_known().is_some_and(|known| {
                known.version == item.version && known.fingerprint == print && known.line == line
            })
        {
            return Ok(None);
        }
        let apart = basing::laid_over(
            &conn,
            item,
            (&bound.path, &bound.bases, bound.presentation.as_ref()),
            types,
        )?;
        let mut recorded = bound.clone();
        recorded.bases.add_written(
            Generation {
                bytes: Some(bound.content_hash.clone()),
                read_back: true,
                apart,
                ..Generation::written(item.version, print, line)
            },
            Since::Nothing,
        );
        state::bind(&conn, &recorded)?;
        Ok(Some(recorded))
    }

    fn behind_by_its_line_alone(
        &self,
        item: &Item,
        bound: &state::Bound,
        rendering: &Rendering<'_>,
    ) -> Result<bool> {
        if !carries_frontmatter(Path::new(&bound.path)) {
            return Ok(false);
        }
        let Ok(found) = self.read_text(self.root.join(&bound.path)) else {
            return Ok(false);
        };
        let document = document::read(&found);
        let line = line_of(&document.front);
        if bound
            .spent()
            .is_some_and(|spent| line.unwrap_or(0) <= spent)
            && !crate::store::item_waits(&*self.core.conn()?, &item.id)?
        {
            return Ok(false);
        }
        let rendered = self.render(
            item,
            &bound.path,
            line,
            rendering.catalog,
            rendering.edge_types,
            (rendering.names, Some(&document), &bound.lines),
        )?;
        Ok(rendered.text.as_ref().is_ok_and(|text| {
            bound.presentation.as_ref().is_some_and(|agreed| {
                agreed.agrees(&document::read(text).presentation(), rendering.edge_types)
            })
        }))
    }

    fn retitled(
        &self,
        item: &Item,
        bound: &state::Bound,
        catalog: &Catalog,
        renaming: &Renaming<'_>,
    ) -> Option<String> {
        if bytes_of(item, catalog).is_some() || !carries_frontmatter(Path::new(&bound.path)) {
            return None;
        }
        let field = fields::title_field(catalog, &item.r#type);
        let title = item.properties.get(field).and_then(Value::as_str)?;
        if self
            .core
            .conn()
            .ok()
            .is_none_or(|conn| crate::store::item_waits(&conn, &item.id).unwrap_or(true))
        {
            return None;
        }
        let was = bound.presentation.as_ref()?.front().get(field);
        let was = match was {
            Some(Value::String(was)) => Some(was.as_str()),
            Some(Value::Null) | None => None,
            Some(_) => return None,
        };
        if !self.follows_title(&bound.path, was, title) {
            return None;
        }
        let path = self.title_path(&item.id, &bound.path, title, renaming)?;
        let refused = self.refused_renames.lock().is_ok_and(|refused| {
            refused.get(&item.id) == Some(&(bound.path.clone(), path.clone()))
        });
        (!refused).then_some(path)
    }

    #[allow(clippy::too_many_arguments)]
    fn path_for(
        &self,
        item: &Item,
        placed: Option<&crate::model::Edge>,
        bound: Option<&state::Bound>,
        withheld: &placement::Withheld,
        settings: &Settings,
        catalog: &Catalog,
        renaming: &Renaming<'_>,
    ) -> Option<String> {
        if let Some(bound) = bound
            && withheld.contains_key(&item.id)
        {
            return Some(bound.path.clone());
        }
        let staying = |path: String| match bound {
            Some(bound) if marfa_rules::names::same(&bound.path, &path) => self
                .retitled(item, bound, catalog, renaming)
                .unwrap_or(path),
            _ => path,
        };
        if let Some(placed) = placed {
            return path_of(placed).and_then(cleaned).map(staying);
        }
        if let Some(bound) = bound {
            return Some(staying(bound.path.clone()));
        }
        let name = new_name(item, catalog);
        match settings.first_placement_for(&item.r#type, catalog) {
            Some(dir) => cleaned(&format!("{dir}/{name}")),
            None => Some(name),
        }
    }

    fn hold_edge_ends(
        &self,
        work: &[(Item, bool)],
        edge_types: &EdgeTypes,
        catalog: &Catalog,
        release: bool,
        limited: &mut Option<super::Limited>,
    ) -> Result<(HashMap<String, String>, Vec<String>)> {
        let mut wanted: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for (item, _) in work {
            if bytes_of(item, catalog).is_none() {
                let recorded = state::records_of(&*self.core.conn()?, &item.id)?
                    .into_iter()
                    .next()
                    .map(|record| record.bound.lines)
                    .unwrap_or_default();
                wanted.extend(self.written_ends(item, edge_types, catalog, &recorded)?);
                wanted.extend(
                    self.core
                        .edges_to(&item.id)?
                        .into_iter()
                        .filter(|edge| edge.edge_type == ATTACHMENT_EDGE)
                        .map(|edge| edge.from_id),
                );
            }
        }
        let mut unread = HashMap::new();
        let recorded = self.hold_ends(&wanted, |id, error| {
            if ends_the_folder_pass(&error) {
                return Err(error);
            }
            *limited = limited.or_else(|| super::Limited::by(&error));
            if !(matches!(error, CoreError::NoServer) || error.is_environmental()) {
                unread.insert(id.to_string(), error.to_string());
            }
            Ok(())
        })?;
        let pinned = wanted
            .iter()
            .filter(|id| !recorded.contains_key(*id))
            .cloned()
            .collect();
        if release {
            let conn = self.core.conn()?;
            for (id, made) in recorded {
                if !wanted.contains(&id) {
                    state::release_edge_end(&conn, &id, made)?;
                }
            }
        }
        Ok((unread, pinned))
    }

    pub(super) fn hold_attachments(
        &self,
        members: &HashSet<String>,
    ) -> Result<HashMap<String, String>> {
        let wanted: std::collections::BTreeSet<String> = self
            .core
            .edges_of_type(ATTACHMENT_EDGE)?
            .into_iter()
            .filter(|edge| members.contains(&edge.to_id))
            .map(|edge| edge.from_id)
            .collect();
        let mut unread = HashMap::new();
        self.hold_ends(&wanted, |id, error| {
            if ends_the_folder_pass(&error) {
                return Err(error);
            }
            unread.insert(id.to_string(), error.to_string());
            Ok(())
        })?;
        Ok(unread)
    }

    fn hold_ends(
        &self,
        wanted: &std::collections::BTreeSet<String>,
        mut unread: impl FnMut(&str, CoreError) -> Result<()>,
    ) -> Result<HashMap<String, bool>> {
        let mut recorded: HashMap<String, bool> =
            state::edge_ends(&*self.core.conn()?)?.into_iter().collect();
        let mut unheld: BTreeMap<String, bool> = BTreeMap::new();
        {
            let conn = self.core.conn()?;
            let tx = conn.unchecked_transaction()?;
            for id in wanted {
                let held = crate::store::item_held(&tx, id)?;
                let absent = state::edge_end_absent(&tx, id)?;
                let known = match held && !absent {
                    true => recorded.get(id).copied(),
                    false => recorded.remove(id),
                };
                let made = match known.filter(|_| !absent) {
                    Some(made) => made,
                    None => {
                        let made = !crate::store::pinned(&tx, id)?;
                        if held && made {
                            crate::store::pin(&tx, id)?;
                        }
                        // Before `pin_many` takes the pin: a stop between the two would leave a pin that looks like another holder's and is never let go.
                        if held || !absent {
                            state::hold_edge_end(&tx, id, made)?;
                        }
                        made
                    }
                };
                if !held {
                    unheld.insert(id.clone(), made);
                }
            }
            tx.commit()?;
        }
        let asked: Vec<String> = unheld.keys().cloned().collect();
        for (id, answer) in self.core.pin_many(&asked) {
            match answer {
                Ok(true) => state::hold_edge_end(&*self.core.conn()?, &id, unheld[&id])?,
                Ok(false) | Err(CoreError::NotFound { .. } | CoreError::Forbidden { .. }) => {
                    state::lack_edge_end(&*self.core.conn()?, &id, unheld[&id])?;
                }
                // The record stays, for the next pull and the status.
                Err(error) => unread(&id, error)?,
            }
        }
        Ok(recorded)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::{STATE_DIR, settings_file, working};
    use crate::model::Draft;
    use crate::{Core, Server};

    #[test]
    fn blob_transport_failure_does_not_complete_a_folder_pull() {
        use crate::store;
        for cause in [
            CoreError::SignedOut {
                origin: "https://marfa.example".into(),
            },
            CoreError::NoKeychain("locked".into()),
            CoreError::Network("token endpoint unavailable".into()),
            CoreError::Redirected {
                origin: String::new(),
                status: 307,
                location: Some("/next".into()),
            },
        ] {
            let server = crate::scripted::Scripted::start();
            let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
            let db = dir.path().join(STATE_DIR).join("core.sqlite");
            std::fs::create_dir_all(db.parent().unwrap()).unwrap();
            let core = working(Core::open(&db, None).unwrap()).unwrap();
            settings_file::bind(&core, "folder").unwrap();
            {
                let conn = core.conn().unwrap();
                store::meta_set(&conn, store::META_EVENT_CURSOR, "10").unwrap();
                store::meta_set(&conn, crate::reach::FENCE, crate::scripted::FENCE).unwrap();
                store::meta_set(&conn, store::META_INSTANCE_ID, crate::scripted::INSTANCE).unwrap();
                store::meta_set(
                    &conn,
                    store::META_SLICE_TYPES,
                    "[\"core.note\",\"core.file\"]",
                )
                .unwrap();
                store::meta_set(&conn, store::META_SLICE_TIER, "library").unwrap();
                store::replace_types(
                    &conn,
                    &[
                        store::testing::wire_type("core.note", None, Some("title")),
                        store::testing::wire_type("core.file", None, Some("title")),
                    ],
                )
                .unwrap();
            }
            core.create_item(&Draft {
                r#type: "core.note".into(),
                properties: serde_json::json!({ "title": "queued", "body": "keep me" })
                    .as_object()
                    .unwrap()
                    .clone(),
                ..Default::default()
            })
            .unwrap();
            drop(core);
            let folder = Folder::open(
                dir.path(),
                Some(Server {
                    url: server.url(),
                    key: "fixture".into(),
                }),
            )
            .unwrap();
            let before = folder.core.queue().unwrap();
            let (expected, answer) = if let CoreError::Redirected {
                status, location, ..
            } = cause
            {
                (
                    CoreError::Redirected {
                        origin: server.url(),
                        status,
                        location,
                    },
                    crate::scripted::Answer::Json {
                        status,
                        body: "{}".into(),
                        headers: vec![("Location".into(), "/next".into())],
                    },
                )
            } else {
                let expected = CoreError::RenewalFailed(Box::new(cause.clone()));
                folder
                    .core
                    .renew_credential_with(Box::new(move |_| Err(cause.clone())));
                (expected, crate::scripted::refusal(401, "unauthorized"))
            };
            let hash = crate::blob::name_of(b"fixture");
            server.on(&format!("/blobs/{hash}/url"), vec![answer]);
            let mut item = store::testing::note("file", "fixture.bin", "", "2026-01-01T00:00:00Z");
            item.r#type = "core.file".into();
            item.properties
                .insert("blob_ref".into(), hash.clone().into());
            let item = {
                let conn = folder.core.conn().unwrap();
                store::upsert_item(&conn, &item, None, &Default::default()).unwrap();
                store::item_by_id(&conn, "file").unwrap().unwrap()
            };
            let catalog = crate::catalog::load(&folder.core.conn().unwrap()).unwrap();
            let names = Names::load(&folder.core.conn().unwrap(), &catalog, &BoundFiles).unwrap();
            let edge_types = EdgeTypes::default();
            let lists = Lists::new(&[], &[]).unwrap();
            let context = crate::reach::Context::capture(&folder.core.conn().unwrap()).unwrap();
            let rendering = Rendering {
                context: std::cell::RefCell::new(context),
                catalog: &catalog,
                names: &names,
                edge_types: &edge_types,
                lists: &lists,
                peers: &Peers::of(&folder, None),
                members: &HashSet::new(),
                pick: None,
                in_place: InPlace::of(&folder.core),
                bound_files: Default::default(),
            };
            let entry = Placing {
                item: &item,
                bound: None,
                want: "fixture.bin".into(),
                placed: Default::default(),
                rank: placement::unplaced_rank(true),
                claim: placement::unplaced_rank(true),
            };
            let mut report = PullReport::default();
            let outcome =
                folder.write_placed(&entry, &rendering, &Default::default(), None, &mut report);
            assert_eq!(outcome.err(), Some(expected));
            assert_eq!(report.absent, 0);
            assert_eq!(folder.core.queue().unwrap(), before);
            assert!(!dir.path().join("fixture.bin").exists());
            assert_eq!(server.seen(&format!("/blobs/{hash}/url")).len(), 1);
        }
    }

    fn folder_of(server: &crate::scripted::Scripted) -> (tempfile::TempDir, Folder) {
        use crate::store;
        let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let db = dir.path().join(STATE_DIR).join("core.sqlite");
        std::fs::create_dir_all(db.parent().unwrap()).unwrap();
        let core = working(Core::open(&db, None).unwrap()).unwrap();
        settings_file::bind(&core, "folder").unwrap();
        {
            let conn = core.conn().unwrap();
            store::meta_set(&conn, store::META_EVENT_CURSOR, "10").unwrap();
            store::meta_set(&conn, crate::reach::FENCE, crate::scripted::FENCE).unwrap();
            store::meta_set(&conn, store::META_INSTANCE_ID, crate::scripted::INSTANCE).unwrap();
            store::meta_set(&conn, store::META_SLICE_TYPES, "[\"core.note\"]").unwrap();
            store::meta_set(&conn, store::META_SLICE_TIER, "library").unwrap();
        }
        drop(core);
        let folder = Folder::open(
            dir.path(),
            Some(Server {
                url: server.url(),
                key: "fixture".into(),
            }),
        )
        .unwrap();
        (dir, folder)
    }

    fn bulk_get_of(ids: &[&String]) -> crate::scripted::Answer {
        let rows: Vec<serde_json::Value> = ids
            .iter()
            .map(|id| {
                serde_json::from_str::<serde_json::Value>(&crate::scripted::item_payload(
                    "item.updated",
                    id,
                    "core.note",
                    1,
                ))
                .unwrap()["item"]
                    .clone()
            })
            .collect();
        let metadata: Vec<serde_json::Value> = ids
            .iter()
            .map(|id| serde_json::json!({"item_id": id, "tags": [], "extensions": {}}))
            .collect();
        let body = serde_json::json!({
            "data": rows, "metadata": metadata, "listed": vec![true; ids.len()]
        });
        crate::scripted::certified(crate::scripted::json(200, &body.to_string()))
    }

    #[test]
    fn a_failure_while_holding_ends_still_records_the_pins_taken() {
        use crate::store;
        let server = crate::scripted::Scripted::start();
        let (_dir, folder) = folder_of(&server);
        let wanted: std::collections::BTreeSet<String> =
            (0..200).map(|at| format!("end-{at:03}")).collect();
        let second: Vec<&String> = wanted.iter().skip(100).collect();
        server.on(
            "/items/bulk-get",
            vec![
                crate::scripted::certified(crate::scripted::refusal(400, "invalid_request")),
                bulk_get_of(&second),
            ],
        );

        let failed = folder.hold_ends(&wanted, |_, error| Err(error));

        assert!(failed.is_err());
        let conn = folder.core.conn().unwrap();
        let owned = |id: &String| (id.clone(), true);
        assert_eq!(
            state::edge_ends(&conn).unwrap(),
            wanted.iter().map(owned).collect::<Vec<_>>(),
            "a pin taken was left out of the record"
        );
        assert!(
            state::unread_ends(&conn)
                .unwrap()
                .iter()
                .eq(wanted.iter().take(100))
        );
        assert!(store::pins(&conn).unwrap().iter().eq(second));
    }

    #[test]
    fn an_end_whose_read_was_cut_off_is_read_again_and_its_pin_is_let_go_by_its_owner_alone() {
        use crate::store;
        let end = "end".to_string();
        let wanted = std::collections::BTreeSet::from([end.clone()]);
        // Whether the folder recorded the end as its own, as another's, or never, when the read was cut off.
        for recorded in [Some(true), Some(false), None] {
            let own = recorded == Some(true);
            let server = crate::scripted::Scripted::start();
            server.on(
                "/items/bulk-get",
                vec![bulk_get_of(&[]), bulk_get_of(&[&end])],
            );
            let (_dir, folder) = folder_of(&server);
            let cut_off = || {
                let conn = folder.core.conn().unwrap();
                store::pin(&conn, &end).unwrap();
                if let Some(made) = recorded {
                    state::hold_edge_end(&conn, &end, made).unwrap();
                }
            };
            let hold = || folder.hold_ends(&wanted, |_, error| Err(error)).unwrap();
            let ends = || state::edge_ends(&folder.core.conn().unwrap()).unwrap();
            let pinned = || store::pinned(&folder.core.conn().unwrap(), &end).unwrap();

            cut_off();
            hold();
            let unread = state::unread_ends(&folder.core.conn().unwrap()).unwrap();
            assert!(
                unread.is_empty(),
                "{recorded:?}: an end the server lacks is owed"
            );
            assert_eq!(pinned(), !own, "{recorded:?}");

            cut_off();
            assert!(!hold().contains_key(&end), "{recorded:?}: not newly held");
            assert!(store::item_held(&folder.core.conn().unwrap(), &end).unwrap());
            assert_eq!(ends(), [(end.clone(), own)]);
            hold();
            assert_eq!(server.seen("/items/bulk-get").len(), 2, "{recorded:?}");
            state::release_edge_end(&folder.core.conn().unwrap(), &end, own).unwrap();
            assert_eq!(pinned(), !own, "{recorded:?}");
        }
    }

    #[test]
    fn an_end_the_server_lacks_is_not_owed_after_a_failed_read_and_is_an_ordinary_one_once_back() {
        use crate::store;
        let end = "end".to_string();
        let wanted = std::collections::BTreeSet::from([end.clone()]);
        // Whether the folder reads the end once it is back, or an app that pins it does.
        for own in [true, false] {
            let server = crate::scripted::Scripted::start();
            server.on(
                "/items/bulk-get",
                vec![
                    bulk_get_of(&[]),
                    crate::scripted::certified(crate::scripted::refusal(400, "invalid_request")),
                    bulk_get_of(&[&end]),
                ],
            );
            let (_dir, folder) = folder_of(&server);
            let hold = || folder.hold_ends(&wanted, |_, error| Err(error));
            let unread = || state::unread_ends(&folder.core.conn().unwrap()).unwrap();
            let pinned = || store::pinned(&folder.core.conn().unwrap(), &end).unwrap();

            hold().unwrap();
            assert_eq!((unread(), pinned()), (vec![], false));
            assert!(hold().is_err(), "the end was not asked for again");
            assert_eq!((unread(), pinned()), (vec![], false));

            if !own {
                folder.core.pin_many(std::slice::from_ref(&end));
            }
            assert!(!hold().unwrap().contains_key(&end), "not newly held");
            assert_eq!(server.seen("/items/bulk-get").len(), 3);
            let conn = folder.core.conn().unwrap();
            assert_eq!(state::edge_ends(&conn).unwrap(), [(end.clone(), own)]);
            state::release_edge_end(&conn, &end, own).unwrap();
            drop(conn);
            assert_eq!(pinned(), !own);
        }
    }

    #[test]
    fn a_file_gone_from_a_path_no_scan_reaches_is_written_where_its_item_wants_it() {
        use crate::store;
        for ignored in [true, false] {
            let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
            let db = dir.path().join(STATE_DIR).join("core.sqlite");
            std::fs::create_dir_all(db.parent().unwrap()).unwrap();
            let core = working(Core::open(&db, None).unwrap()).unwrap();
            settings_file::bind(&core, "folder").unwrap();
            let item = {
                let conn = core.conn().unwrap();
                store::meta_set(&conn, store::META_EVENT_CURSOR, "10").unwrap();
                store::meta_set(&conn, crate::reach::FENCE, crate::scripted::FENCE).unwrap();
                store::meta_set(&conn, store::META_INSTANCE_ID, crate::scripted::INSTANCE).unwrap();
                store::meta_set(&conn, store::META_SLICE_TYPES, "[\"core.note\"]").unwrap();
                store::meta_set(&conn, store::META_SLICE_TIER, "library").unwrap();
                store::replace_types(
                    &conn,
                    &[store::testing::wire_type("core.note", None, Some("title"))],
                )
                .unwrap();
                let note = store::testing::note("note", "a", "body", "2026-01-01T00:00:00Z");
                store::upsert_item(&conn, &note, None, &Default::default()).unwrap();
                let bound = state::Bound {
                    path: "x/a.md".into(),
                    item_id: "note".into(),
                    identity: None,
                    volume: state::Volume::Own,
                    content_hash: state::hash(b"---\ntitle: a\n---\nbody\n"),
                    presentation: None,
                    blob: None,
                    written_hash: None,
                    links: Vec::new(),
                    embeds: Vec::new(),
                    lines: Vec::new(),
                    edit_line: None,
                    held: None,
                    writes: state::Writes::default(),
                    bases: Default::default(),
                };
                state::bind(&conn, &bound).unwrap();
                (store::item_by_id(&conn, "note").unwrap().unwrap(), bound)
            };
            drop(core);
            let (item, bound) = item;
            let folder = Folder::open(dir.path(), None).unwrap();
            let catalog = crate::catalog::load(&folder.core.conn().unwrap()).unwrap();
            let names = Names::load(&folder.core.conn().unwrap(), &catalog, &BoundFiles).unwrap();
            let edge_types = EdgeTypes::default();
            let ignore = if ignored { vec!["x/**".into()] } else { vec![] };
            let lists = Lists::new(&[], &ignore).unwrap();
            let context = crate::reach::Context::capture(&folder.core.conn().unwrap()).unwrap();
            let rendering = Rendering {
                context: std::cell::RefCell::new(context),
                catalog: &catalog,
                names: &names,
                edge_types: &edge_types,
                lists: &lists,
                peers: &Peers::of(&folder, None),
                members: &HashSet::new(),
                pick: None,
                in_place: InPlace::of(&folder.core),
                bound_files: Default::default(),
            };
            let entry = Placing {
                item: &item,
                bound: Some(bound),
                want: "a.md".into(),
                placed: Default::default(),
                rank: placement::unplaced_rank(false),
                claim: placement::unplaced_rank(false),
            };
            let mut report = PullReport::default();
            folder
                .write_placed(&entry, &rendering, &Default::default(), None, &mut report)
                .unwrap();
            let written = dir.path().join("a.md").exists();
            if ignored {
                assert!(written, "{report:?}");
                assert_eq!(report.unwritten, 0, "{report:?}");
                assert!(report.flagged.is_empty(), "{report:?}");
            } else {
                assert!(!written, "{report:?}");
                assert_eq!(report.unwritten, 1, "{report:?}");
                assert_eq!(
                    (
                        report.flagged[0].path.as_str(),
                        report.flagged[0].reason.as_str()
                    ),
                    (
                        "x/a.md",
                        "the file is gone since the scan read it, and the next scan tells whether it moved"
                    )
                );
            }
        }
    }

    #[test]
    fn a_name_from_a_title_fits_a_file_system_and_holds_no_control_character() {
        assert_eq!(name_from_title("a/b\\c:d", Some(".md")), "a-b-c-d.md");
        assert_eq!(
            name_from_title("Line one\nLine two\tend\u{7f}", Some(".md")),
            "Line one Line two end.md"
        );
        assert_eq!(name_from_title(" \n.hidden\r", Some(".md")), "hidden.md");
        assert_eq!(name_from_title("\t\n", Some(".md")), "untitled.md");

        let long = "\u{65e5}".repeat(100);
        let named = name_from_title(&long, Some(".md"));
        assert!(named.len() <= 255, "{} bytes", named.len());
        assert_eq!(named, format!("{}.md", "\u{65e5}".repeat(84)));
        let emoji = format!("x{}", "\u{1f600}".repeat(80));
        let named = name_from_title(&emoji, Some(".md"));
        assert_eq!(named, format!("x{}.md", "\u{1f600}".repeat(62)));

        let photo = name_from_title(&format!("{}.jpeg", "p".repeat(300)), None);
        assert_eq!(photo, format!("{}.jpeg", "p".repeat(250)));
        let dotted = format!("Plan.{}", "q".repeat(300));
        let named = name_from_title(&dotted, None);
        assert_eq!(named.len(), 255);
        assert!(named.starts_with("Plan.q"));
        let exact = format!("{}.md", "e".repeat(252));
        assert_eq!(name_from_title(&"e".repeat(252), Some(".md")), exact);
    }

    fn file_named(title: &str, mime_type: Option<&str>) -> String {
        name_from_title(title, needed_extension(title, mime_type).as_deref())
    }

    #[test]
    fn a_file_item_takes_the_extension_its_type_needs_where_its_title_has_none() {
        assert_eq!(
            file_named("Boiler receipt", Some("application/pdf")),
            "Boiler receipt.pdf"
        );
        assert_eq!(
            file_named("Holiday", Some("IMAGE/JPEG; q=1")),
            "Holiday.jpg"
        );
        assert_eq!(file_named("a/b", Some("image/png")), "a-b.png");
        assert_eq!(file_named("scan.png", Some("application/pdf")), "scan.png");
        assert_eq!(
            file_named("v1.2 notes", Some("application/pdf")),
            "v1.2 notes"
        );
        assert_eq!(file_named("Blob", Some("application/octet-stream")), "Blob");
        assert_eq!(file_named("Blob", None), "Blob");
        assert_eq!(file_named("Notes", Some("text/markdown")), "Notes");
        assert_eq!(file_named("Notes", Some("text/plain")), "Notes");
        let long = file_named(&"p".repeat(300), Some("application/pdf"));
        assert_eq!(long, format!("{}.pdf", "p".repeat(251)));
        let dotted = file_named(
            &format!("Plan.{}", "q".repeat(300)),
            Some("application/pdf"),
        );
        assert_eq!(dotted.len(), 255);
        assert!(dotted.starts_with("Plan.q") && dotted.ends_with(".pdf"));
    }
}
