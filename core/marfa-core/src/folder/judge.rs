use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

use super::bases::{Bases, Generation, Since};
use super::elsewhere::MovedCopy;
use super::lines::{Unmade, Unsent};
use super::push::{file_item_draft, new_document};
use super::{
    BoundFiles, Catalog, CoreError, EdgeTypes, FILE_TYPE, Flagged, Folder, Hold, Item, ItemState,
    Names, Resolver, Result, ScanReport, Scanned, Settings, Value, bytes_of, bytes_type,
    carries_frontmatter, document, executable, fields, identity, is_document,
    local_admission_refusal, shown, state,
};
use crate::model::{QueuedWrite, Verdict};
use crate::wire::WireSnapshot;

// folder-files/unproven-copy-moved
fn moved_bases(moved: &MovedCopy, write: &str) -> (Bases, String) {
    let mut bases = moved.record.bases.clone();
    bases.placement_due = true;
    for sent in bases.sent_writes() {
        bases.remove_sent(&sent);
    }
    let create = moved.create.clone();
    let bytes = create
        .bytes
        .clone()
        .unwrap_or_else(|| moved.record.content_hash.clone());
    bases.add_sent(
        Generation {
            bytes: create.bytes,
            read_back: create.read_back,
            ..Generation::sent(write, 0, create.line, false)
        },
        None,
    );
    (bases, bytes)
}

/// What a pass's judging left for a later pass to see to.
#[derive(Debug, Default, Clone, PartialEq)]
pub(super) struct Judging {
    // Each file judging looked at, with the hold and writes it had then.
    looked_at: HashMap<String, (Option<Hold>, Vec<String>)>,
    /// Judging stopped because the server was out of reach or the disk full, with files left to judge.
    pub(super) cut: bool,
    pub(super) limited: Option<super::Limited>,
}

impl Judging {
    pub(super) fn limit_alone(self) -> Judging {
        Judging {
            limited: self.limited,
            ..Judging::default()
        }
    }
}

fn hold_of(bound: &state::Bound) -> (Option<Hold>, Vec<String>) {
    (
        bound.held.clone(),
        bound
            .writes
            .queued
            .iter()
            .map(|queued| queued.id.clone())
            .collect(),
    )
}

/// Only a `500` is taken for one bad item; a `502`, `503` or `504` is the server, for every file.
pub(super) fn out_for_every_file(error: &CoreError) -> bool {
    match error {
        CoreError::Server { status, .. } | CoreError::Unnamed { status, .. } if *status == 500 => {
            false
        }
        CoreError::StorageFull(_) => true,
        _ => error.is_unreachable(),
    }
}

/// The history the server holds of each item read this pass; `None` where it holds none the key may read.
type Histories = HashMap<String, Option<Vec<WireSnapshot>>>;

fn snapshot_item(base: &Item, snapshot: &WireSnapshot) -> Result<Item> {
    Ok(Item {
        r#type: snapshot.r#type.clone(),
        tier: crate::model::Tier::parse_wire(snapshot.tier.as_deref())?.or(base.tier),
        occurred_at: snapshot.occurred_at.clone(),
        source_id: snapshot.source_id.clone(),
        properties: snapshot.properties.clone(),
        version: snapshot.version,
        ..base.clone()
    })
}

/// Whether two documents hold the same versioned content: body, properties, type, tier and time, apart from tags, state and edge lines.
fn same_content(a: &document::Document, b: &document::Document, edge_types: &EdgeTypes) -> bool {
    if a.body != b.body {
        return false;
    }
    let (Ok(a), Ok(b)) = (
        fields::read(&a.front, edge_types),
        fields::read(&b.front, edge_types),
    ) else {
        return false;
    };
    let named = |x: &Option<String>, y: &Option<String>| x.is_none() || y.is_none() || x == y;
    if !named(&a.lines.r#type, &b.lines.r#type)
        || a.lines.tier.zip(b.lines.tier).is_some_and(|(x, y)| x != y)
        || !named(&a.lines.occurred_at, &b.lines.occurred_at)
    {
        return false;
    }
    let null = Value::Null;
    a.properties.keys().chain(b.properties.keys()).all(|field| {
        marfa_rules::number::same_value(
            a.properties.get(field).unwrap_or(&null),
            b.properties.get(field).unwrap_or(&null),
        )
    })
}

/// Holds each file of the item, so that no pull writes over it, until judging compares it with what the server holds.
pub(crate) fn hold_to_judge(conn: &rusqlite::Connection, item_id: &str) -> Result<()> {
    for mut record in state::records_of(conn, item_id)? {
        if !record.bound.unproven() {
            record.bound.held = Some(Hold::BaseGone);
            record.keep(conn)?;
        }
    }
    Ok(())
}

impl Folder {
    /// folder-files/unproven-same-adopted and -different-copy: judges each file held for it. Answers whether it queued a write.
    pub(super) fn judge_held(
        &self,
        watched: bool,
        flagged: &mut Vec<Flagged>,
        judging: &mut Judging,
    ) -> Result<bool> {
        let mut queued = self.place_copies()? | self.give_judged_beside()?;
        let held = state::bound_judging(&*self.core.conn()?)?;
        if held.is_empty() {
            return Ok(queued);
        }
        judging.looked_at.extend(
            held.iter()
                .map(|bound| (bound.path.clone(), hold_of(bound))),
        );
        if watched && self.behind_own_write()? {
            judging.cut = true;
            return Ok(queued);
        }
        // Judged on what the server holds now, so a copy another directory or device made is found; a watch's stream keeps the copy current itself.
        if !watched {
            match self.hearing_read(|| self.core.catch_up()) {
                Ok(_) => {}
                Err(error) if error.is_environmental() => {
                    judging.limited = super::Limited::by(&error);
                    return Ok(queued);
                }
                // A copy that must be read again first is the sync's to rebuild; the files are judged on a later pass.
                Err(CoreError::CopyExpired { .. }) => return Ok(queued),
                Err(error) => return Err(error),
            }
        }
        let settings = self.settings()?;
        let (catalog, edge_types) = self.edge_catalog()?;
        let mut histories = Histories::new();
        let names = OnceCell::new();
        for bound in held {
            match self.judge(
                &bound,
                &settings,
                (&catalog, &edge_types, &names),
                &mut histories,
                flagged,
            ) {
                Ok(made) => queued |= made,
                // A fault in this file leaves it held and judging goes on; a fault beyond it cuts judging, and the failing pass retries.
                Err(error) if error.is_environmental() => {
                    crate::telemetry::degraded!(&error);
                    if out_for_every_file(&error) {
                        judging.cut = true;
                        judging.limited = super::Limited::by(&error);
                        break;
                    }
                }
                Err(error) => crate::telemetry::degraded!(&error),
            }
        }
        Ok(self.give_judged_beside()? || queued)
    }

    /// The files held to be judged now that judging did not look at as they are held: one held after it ran, or held again with other writes.
    pub(super) fn held_again(&self, judging: &Judging) -> Result<HashSet<String>> {
        let held = state::bound_judging(&*self.core.conn()?)?;
        Ok(held
            .iter()
            .filter(|bound| judging.looked_at.get(&bound.path) != Some(&hold_of(bound)))
            .map(|bound| bound.path.clone())
            .collect())
    }

    fn judge(
        &self,
        bound: &state::Bound,
        settings: &Settings,
        (catalog, edge_types, names): (&Catalog, &EdgeTypes, &OnceCell<Names>),
        histories: &mut Histories,
        flagged: &mut Vec<Flagged>,
    ) -> Result<bool> {
        super::landing::crash_if_named(&self.root.join(&bound.path), "crash-while-judging");
        let file = match self.read_now(&bound.path, edge_types) {
            Ok(Some(file)) => file,
            Ok(None) => {
                self.let_go_judged(bound)?;
                return Ok(false);
            }
            // As a file it cannot read: looked at, and left held.
            Err(CoreError::Io(_)) => return Ok(false),
            Err(error) => return Err(error),
        };
        if file.unreadable.is_some() {
            return Ok(false);
        }
        let refused_copy = {
            let conn = self.core.conn()?;
            let mine = self.own_unsettled(&conn, bound)?;
            let waiting = crate::store::waiting_writes_for_item(&conn, &bound.item_id)?;
            if waiting
                .iter()
                .any(|write| write.verdict.is_none() && !mine.contains(&write.id))
            {
                return Ok(false);
            }
            waiting.iter().any(super::conflicts::refused_copy)
        };
        // The server's item, not one a blocked write of this file still shows over it.
        let beneath = crate::store::beneath_item(&*self.core.conn()?, &bound.item_id)?;
        let held = match beneath {
            Some(item) => Some(item),
            None => self.core.get(&bound.item_id)?,
        };
        #[cfg(debug_assertions)]
        crate::fault::hold(|| format!("folder-judging:{}", bound.path));
        if let Some(item) = &held
            && self.shows(item, &file, catalog, edge_types, names)?
        {
            let print = super::bases::print_at(&*self.core.conn()?, &item.id, item.version)?;
            return match self.bind_judged(
                bound,
                &file,
                item,
                (item.version, print),
                None,
                (catalog, edge_types, names),
                flagged,
            )? {
                Some(queued) => Ok(self
                    .queue_judged_edges(&file, &item.id, catalog, edge_types, flagged)?
                    || queued),
                None => Ok(false),
            };
        }
        if let Some(found) = self.copy_shown(&bound.item_id, &file, catalog, edge_types, names)? {
            let Ok(copy) = found else {
                return self
                    .hold_judged(bound, &file, Hold::SameAsCopy)
                    .map(|()| false);
            };
            let print = super::bases::print_at(&*self.core.conn()?, &copy.id, copy.version)?;
            return match self.bind_judged(
                bound,
                &file,
                &copy,
                (copy.version, print),
                Some(bound.item_id.clone()),
                (catalog, edge_types, names),
                flagged,
            )? {
                Some(queued) => Ok(self
                    .queue_judged_edges(&file, &copy.id, catalog, edge_types, flagged)?
                    || queued),
                None => Ok(false),
            };
        }
        if let Some(item) = &held
            && let Some((version, print)) =
                self.behind_at(item, &file, catalog, edge_types, names, histories)?
        {
            return match self.bind_judged(
                bound,
                &file,
                item,
                (version, Some(print)),
                None,
                (catalog, edge_types, names),
                flagged,
            )? {
                Some(queued) => Ok(self
                    .queue_judged_edges(&file, &item.id, catalog, edge_types, flagged)?
                    || queued),
                None => Ok(false),
            };
        }
        // folder-files/unproven-copy-refused: held until the person settles it.
        if refused_copy {
            return Ok(false);
        }
        self.make_copy(
            bound,
            &file,
            (held.as_ref(), None),
            settings,
            (catalog, edge_types),
            flagged,
        )
    }

    /// folder-files/unproven-adds-only: queues the edge lines and links of a file just bound by judging that its item lacks, except a line the item's record shows a pull took out, and records them on the binding.
    fn queue_judged_edges(
        &self,
        file: &Scanned,
        item_id: &str,
        catalog: &Catalog,
        edge_types: &EdgeTypes,
        flagged: &mut Vec<Flagged>,
    ) -> Result<bool> {
        let Some(bound) = state::bound_at(&*self.core.conn()?, &file.key)? else {
            return Ok(false);
        };
        if bound.item_id != item_id || bound.blob.is_some() || !is_document(&file.path) {
            return Ok(false);
        }
        // A binding judging made records no lines; only a copy's record of its original proves one taken out (folder-files/unproven-adds-taken-out).
        let pending = self.edge_work(file, item_id, Some(&bound))?;
        let mut resolver = Resolver::new(&self.core, catalog, &BoundFiles, &crate::NEVER_STOPPED);
        let names = pending.lookup_names(edge_types);
        let _ = resolver.prefetch(names.iter().map(String::as_str));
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
            return judged.map(|_| false);
        }
        let any = !queued.is_empty();
        let now = state::copy_moment(&*self.core.conn()?)?;
        let mut report = ScanReport::default();
        self.record_edges(&pending, judged, queued, &now, &mut report)?;
        flagged.append(&mut report.flagged);
        Ok(any)
    }

    pub(super) fn edge_catalog(&self) -> Result<(Catalog, EdgeTypes)> {
        let conn = self.core.conn()?;
        Ok((crate::catalog::load(&conn)?, EdgeTypes::load(&conn)?))
    }

    /// The writes of this binding a blocked or dead verdict left, which judging the file replaces.
    fn own_unsettled(
        &self,
        conn: &rusqlite::Connection,
        bound: &state::Bound,
    ) -> Result<Vec<String>> {
        let mut mine = Vec::new();
        for queued in &bound.writes.queued {
            if let Some(write) = crate::store::queued_write(conn, &queued.id)?
                && matches!(write.verdict, Some(Verdict::Blocked | Verdict::Dead))
            {
                mine.push(write.id);
            }
        }
        Ok(mine)
    }

    /// Withdraws the writes judging replaces, in the transaction that records the verdict.
    fn withdraw_replaced(conn: &rusqlite::Connection, bound: &state::Bound) -> Result<()> {
        for queued in bound.writes.queued.iter().rev() {
            let Some(write) = crate::store::queued_write(conn, &queued.id)? else {
                continue;
            };
            if !matches!(write.verdict, Some(Verdict::Blocked | Verdict::Dead)) {
                continue;
            }
            let held = crate::store::held_for(conn, &write.id)?;
            crate::store::withdraw(conn, &write, &held)?;
        }
        crate::row_writes::flush(conn)?;
        Ok(())
    }

    pub(super) fn read_now(&self, key: &str, edge_types: &EdgeTypes) -> Result<Option<Scanned>> {
        let path = self.root.join(key);
        let bytes = match self.read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(CoreError::Io(error.to_string())),
        };
        let metadata = self.metadata(&path).ok();
        let (text, not_text) = super::scan::kept_text(&path, &bytes);
        let read =
            (not_text.is_none() && carries_frontmatter(&path)).then(|| document::read(&text));
        let unreadable = match not_text {
            None => read.as_ref().and_then(|read| {
                read.unreadable
                    .clone()
                    .or_else(|| fields::read(&read.front, edge_types).err())
            }),
            Some(reason) => Some(reason.to_string()),
        };
        Ok(Some(Scanned {
            key: key.to_string(),
            mark: metadata
                .as_ref()
                .and_then(identity::of)
                .map(|found| found.key()),
            volume: self.volume_now(key),
            linked: metadata.as_ref().is_some_and(identity::hard_linked),
            born: metadata.as_ref().and_then(identity::born),
            executable: self
                .keeps_permissions()
                .then(|| metadata.as_ref().is_some_and(|found| executable::of(found))),
            hash: state::hash(&bytes),
            id: super::id_named(&path, &bytes, read.as_ref()),
            line: read
                .as_ref()
                .filter(|read| read.unreadable.is_none())
                .and_then(|read| super::line_of(&read.front)),
            text,
            unreadable,
            deferred: false,
            source: Some(bytes),
            folded: false,
            path,
        }))
    }

    /// The file's bytes are what was judged, read again at the decision.
    fn unchanged(&self, file: &Scanned) -> bool {
        self.read(&file.path)
            .is_ok_and(|bytes| state::hash(&bytes) == file.hash)
    }

    /// The names a render reads, loaded once for the pass.
    fn names_of<'a>(&self, names: &'a OnceCell<Names>, catalog: &Catalog) -> Result<&'a Names> {
        if let Some(loaded) = names.get() {
            return Ok(loaded);
        }
        let loaded = Names::load(&*self.core.conn()?, catalog, &BoundFiles)?;
        Ok(names.get_or_init(|| loaded))
    }

    /// Whether the file holds `item`'s versioned content, whatever its version line names.
    fn shows(
        &self,
        item: &Item,
        file: &Scanned,
        catalog: &Catalog,
        edge_types: &EdgeTypes,
        names: &OnceCell<Names>,
    ) -> Result<bool> {
        if let Some(blob) = bytes_of(item, catalog) {
            return Ok(file.source.as_deref().map(crate::blob::name_of).as_deref() == Some(blob));
        }
        if !is_document(&file.path) {
            return Ok(false);
        }
        let document = file.document();
        if !carries_frontmatter(&file.path) {
            let body = item
                .properties
                .get(fields::body_field(catalog, &item.r#type))
                .and_then(Value::as_str)
                .unwrap_or_default();
            return Ok(document.body == body);
        }
        let names = self.names_of(names, catalog)?;
        let rendered = self.render(
            item,
            &file.key,
            file.line,
            catalog,
            edge_types,
            (names, Some(&document), &[]),
        )?;
        Ok(rendered
            .text
            .as_ref()
            .is_ok_and(|text| same_content(&document::read(text), &document, edge_types)))
    }

    /// Whether the file's bytes are what a pull writes for `item` at the line it carries into a new file.
    fn renders_as(
        &self,
        item: &Item,
        file: &Scanned,
        catalog: &Catalog,
        edge_types: &EdgeTypes,
        names: &OnceCell<Names>,
    ) -> Result<bool> {
        let typed = carries_frontmatter(&file.path).then(|| file.document());
        // As `found_as_written`: a comment or an empty property the person added is theirs.
        if typed.as_ref().is_some_and(|typed| {
            typed.holds_unread_text()
                || typed.front.iter().any(|(name, value)| {
                    value.is_null() && item.properties.get(name) != Some(&Value::Null)
                })
        }) {
            return Ok(false);
        }
        let names = self.names_of(names, catalog)?;
        let rendered = self.render(
            item,
            &file.key,
            file.line,
            catalog,
            edge_types,
            (names, typed.as_ref(), &[]),
        )?;
        Ok(rendered
            .text
            .is_ok_and(|text| state::hash(text.as_bytes()) == file.hash))
    }

    /// A conflicted copy of `original` the copy holds whose content the file shows: `Err` where another file here is bound to it.
    fn copy_shown(
        &self,
        original: &str,
        file: &Scanned,
        catalog: &Catalog,
        edge_types: &EdgeTypes,
        names: &OnceCell<Names>,
    ) -> Result<Option<std::result::Result<Item, ()>>> {
        for edge in self.core.edges_to(original)? {
            if edge.edge_type != "derived-from" {
                continue;
            }
            let Some(copy) = self.core.get(&edge.from_id)? else {
                continue;
            };
            if !self.shows(&copy, file, catalog, edge_types, names)? {
                continue;
            }
            let records = state::records_of(&*self.core.conn()?, &copy.id)?;
            let elsewhere = records.iter().any(|record| record.bound.path != file.key);
            return Ok(Some(if elsewhere { Err(()) } else { Ok(copy) }));
        }
        // A copy asked for and not yet landed has no derived-from link in the copy, only its file's binding.
        let pending = state::records_of_copies(&*self.core.conn()?)?;
        for other in pending {
            if other.path == file.key || other.bases.copy_of.as_deref() != Some(original) {
                continue;
            }
            if let Some(copy) = self.core.get(&other.item_id)?
                && self.shows(&copy, file, catalog, edge_types, names)?
            {
                return Ok(Some(Err(())));
            }
        }
        Ok(None)
    }

    /// folder-files/unproven-behind: the latest earlier version the server holds whose content the file shows.
    fn behind_at(
        &self,
        item: &Item,
        file: &Scanned,
        catalog: &Catalog,
        edge_types: &EdgeTypes,
        names: &OnceCell<Names>,
        histories: &mut Histories,
    ) -> Result<Option<(i64, String)>> {
        let snapshots = match histories.get(&item.id) {
            Some(read) => read.clone(),
            None => {
                let read = crate::recovery::snapshots(self.core.http()?, &item.id)?;
                histories.insert(item.id.clone(), read.clone());
                read
            }
        };
        let lined = carries_frontmatter(&file.path) && bytes_of(item, catalog).is_none();
        for snapshot in snapshots.iter().flatten().rev() {
            if snapshot.version >= item.version
                || lined && file.line.is_some_and(|line| line != snapshot.version)
            {
                continue;
            }
            let Some(print) = snapshot.fingerprint() else {
                continue;
            };
            if self.shows(
                &snapshot_item(item, snapshot)?,
                file,
                catalog,
                edge_types,
                names,
            )? {
                return Ok(Some((snapshot.version, print)));
            }
        }
        Ok(None)
    }

    /// Binds the file to `item` at `at`, a version the server holds with the file's content, and adds the tags and placement it holds that the item lacks, apart from a tag the item's record shows a pull took out, which it flags. Answers whether it queued a write, or `None` where the file changed and nothing was bound.
    #[allow(clippy::too_many_arguments)]
    fn bind_judged(
        &self,
        bound: &state::Bound,
        file: &Scanned,
        item: &Item,
        at: (i64, Option<String>),
        copy_of: Option<String>,
        (catalog, edge_types, names): (&Catalog, &EdgeTypes, &OnceCell<Names>),
        flagged: &mut Vec<Flagged>,
    ) -> Result<Option<bool>> {
        let blob = bytes_of(item, catalog).map(str::to_string);
        let lines = if carries_frontmatter(&file.path) && blob.is_none() {
            fields::read(&file.document().front, edge_types)
                .unwrap_or_default()
                .lines
        } else {
            fields::Lines::default()
        };
        // Only bytes the folder would write itself are its to remove or replace unasked.
        // A file the person put here for an item outside the folder's states stays theirs; one of an item in the bin goes with it.
        let written = (item.state == ItemState::Trashed
            || self.settings()?.holds_state(item.state))
            && (blob.is_some()
                || at.0 == item.version
                    && self.renders_as(item, file, catalog, edge_types, names)?);
        #[cfg(debug_assertions)]
        crate::fault::hold(|| format!("folder-judged:{}", file.key));
        if !self.unchanged(file) {
            return Ok(None);
        }
        let mut writes = state::Writes {
            save: bound.writes.save + 1,
            // It shows a version of its item, so nothing of an edit.
            refused: (bound.writes.refused.iter())
                .filter(|refused| refused.change != state::Change::Edit)
                .cloned()
                .collect(),
            beside: bound
                .writes
                .beside
                .clone()
                .filter(|_| item.id == bound.item_id),
            ..state::Writes::default()
        };
        // folder-files/unproven-adds-only, folder-files/unproven-adds-taken-out
        let recorded =
            super::shown::shown(&*self.core.conn()?, &item.id)?.and_then(|shown| shown.tags);
        let taken_out = |tag: &String| tag_taken_out(recorded.as_ref(), file.line, tag);
        let mut queued = false;
        let mut unmade = Vec::new();
        for tag in lines.tags.iter().flatten() {
            if item.tags.contains(tag) {
                continue;
            }
            if taken_out(tag) {
                unmade.push(tag.clone());
                continue;
            }
            match self.core.add_tag(&item.id, tag) {
                Ok(write) => {
                    writes.queued.push(state::Queued {
                        id: write.id,
                        save: writes.save,
                        line: None,
                        default: false,
                    });
                    queued = true;
                }
                Err(error) if local_admission_refusal(&error) => {}
                Err(error) => return Err(error),
            }
        }
        if self.placement(&item.id)?.is_none() {
            queued |= self.place(&item.id, &file.key, &self.refused_placements()?)?;
        }
        let copied = copy_of.is_some();
        let mut bases = Bases::fresh();
        bases.copy_of = copy_of;
        bases.executable = blob.as_ref().and(file.executable);
        bases.add_written(
            Generation {
                bytes: Some(file.hash.clone()),
                read_back: true,
                ..Generation::written(at.0, at.1, file.line)
            },
            Since::Nothing,
        );
        let mut conn = self.core.conn()?;
        let tx = conn.transaction()?;
        Self::withdraw_replaced(&tx, bound)?;
        if bound.item_id != item.id {
            state::journal_clear(&tx, &bound.path, &bound.item_id)?;
        }
        if let Some(original) = &bases.copy_of {
            let mut record = super::shown::shown(&tx, &item.id)?.unwrap_or_default();
            if record.original.is_none() {
                record.original = Some(super::shown::snapshot_of(&tx, original, file.line)?);
                record.original_tags = super::shown::tags_snapshot_of(&tx, original, file.line)?;
            }
            super::shown::keep(&tx, &item.id, &record)?;
        }
        state::bind(
            &tx,
            &state::Bound {
                path: file.key.clone(),
                item_id: item.id.clone(),
                identity: file.recorded_mark(),
                volume: file.volume.clone(),
                content_hash: file.hash.clone(),
                presentation: (blob.is_none()).then(|| file.document().presentation()),
                blob,
                written_hash: written.then(|| file.hash.clone()),
                links: Vec::new(),
                embeds: Vec::new(),
                lines: Vec::new(),
                edit_line: None,
                held: None,
                writes,
                bases,
            },
        )?;
        tx.commit()?;
        if !unmade.is_empty() {
            flagged.push(unmade_flag(
                &file.key,
                &unmade,
                recorded.as_ref(),
                (file.line, copied),
            ));
        }
        Ok(Some(queued))
    }

    fn hold_judged(&self, bound: &state::Bound, file: &Scanned, hold: Hold) -> Result<()> {
        let mut kept = bound.clone();
        kept.held = Some(hold);
        kept.content_hash = file.hash.clone();
        state::bind(&*self.core.conn()?, &kept)
    }

    /// folder-files/unproven-held: a file gone while it was judged takes nothing of its item with it.
    fn let_go_judged(&self, bound: &state::Bound) -> Result<()> {
        let mut conn = self.core.conn()?;
        let tx = conn.transaction()?;
        Self::withdraw_replaced(&tx, bound)?;
        state::unbind(&tx, &bound.path)?;
        state::journal_clear(&tx, &bound.path, &bound.item_id)?;
        tx.commit()?;
        Ok(())
    }

    // folder-files/unproven-copy-moved
    pub(super) fn ask_moved_copy(
        &self,
        moved: &MovedCopy,
        file: &Scanned,
        settings: &Settings,
        catalog: &Catalog,
        edge_types: &EdgeTypes,
    ) -> Result<bool> {
        let Some(original) = moved.record.bases.copy_of.clone() else {
            return Ok(false);
        };
        let bound = state::Bound {
            path: file.key.clone(),
            item_id: original.clone(),
            identity: file.recorded_mark(),
            content_hash: file.hash.clone(),
            written_hash: None,
            held: None,
            writes: state::Writes::default(),
            bases: Bases::fresh(),
            ..moved.record.clone()
        };
        let held = self.core.get(&original)?;
        self.make_copy(
            &bound,
            file,
            (held.as_ref(), Some(moved)),
            settings,
            (catalog, edge_types),
            &mut Vec::new(),
        )
    }

    /// folder-files/unproven-different-copy and -copy-bound: asks for a conflicted copy under an ID made here, and binds the file to it in the same step.
    fn make_copy(
        &self,
        bound: &state::Bound,
        file: &Scanned,
        (held, again): (Option<&Item>, Option<&MovedCopy>),
        settings: &Settings,
        (catalog, edge_types): (&Catalog, &EdgeTypes),
        flagged: &mut Vec<Flagged>,
    ) -> Result<bool> {
        let original = bound.item_id.clone();
        let copy_id = again.map_or_else(
            || uuid::Uuid::now_v7().to_string(),
            |moved| moved.record.item_id.clone(),
        );
        let bytes_item = bound.blob.is_some()
            || held.is_some_and(|item| bytes_of(item, catalog).is_some())
            || !is_document(&file.path);
        let mut lines = fields::Lines::default();
        let laid = again
            .and_then(|moved| moved.draft.clone())
            .filter(|_| !bytes_item);
        let mut draft = if let Some(laid) = laid {
            lines.tags = Some(laid.tags.clone());
            laid
        } else if bytes_item {
            let file_type = held
                .map(|item| item.r#type.clone())
                .or_else(|| bytes_type(&file.path, catalog))
                .unwrap_or_else(|| FILE_TYPE.to_string());
            file_item_draft(file, file_type, settings, catalog)
        } else {
            let mut document = file.document();
            if let Some(item) = held {
                let front = &mut document.front;
                front
                    .entry(fields::TYPE_FIELD)
                    .or_insert_with(|| Value::String(item.r#type.clone()));
                if let Some(tier) = item.tier {
                    front
                        .entry(fields::TIER_FIELD)
                        .or_insert_with(|| Value::String(tier.as_str().into()));
                }
                front
                    .entry(fields::OCCURRED_AT_FIELD)
                    .or_insert_with(|| Value::String(item.occurred_at.clone()));
            }
            match new_document(&file.key, &document, (settings, catalog, edge_types)) {
                Ok(made) => {
                    lines = made.read.lines.clone();
                    made.draft
                }
                Err(flagged) => {
                    self.hold_judged(bound, file, Hold::CopyRefused(flagged.reason))?;
                    return Ok(false);
                }
            }
        };
        draft.id = Some(copy_id.clone());
        draft.tags = lines.tags.clone().unwrap_or_default();
        draft.source = None;
        draft.source_id = None;
        #[cfg(debug_assertions)]
        crate::fault::hold(|| format!("folder-judged:{}", file.key));
        if !self.unchanged(file) {
            return Ok(false);
        }
        // folder-files/unproven-adds-taken-out: a copy asked for again keeps the tags it was first asked with.
        let recorded = match again {
            Some(_) => None,
            None => {
                super::shown::shown(&*self.core.conn()?, &original)?.and_then(|shown| shown.tags)
            }
        };
        let unmade: Vec<String> = draft
            .tags
            .iter()
            .filter(|tag| tag_taken_out(recorded.as_ref(), file.line, tag))
            .cloned()
            .collect();
        draft.tags.retain(|tag| !unmade.contains(tag));
        let presentation = (!bytes_item).then(|| file.document().presentation());
        let blob = bytes_item
            .then(|| file.source.as_deref().map(crate::blob::name_of))
            .flatten();
        let bind = |tx: &rusqlite::Connection, queued: &QueuedWrite| -> Result<()> {
            Self::withdraw_replaced(tx, bound)?;
            if again.is_none() {
                super::shown::keep(
                    tx,
                    &copy_id,
                    &super::shown::Shown {
                        original: Some(super::shown::snapshot_of(tx, &original, file.line)?),
                        original_tags: super::shown::tags_snapshot_of(tx, &original, file.line)?,
                        ..super::shown::Shown::default()
                    },
                )?;
            }
            let (bases, content_hash) = match again {
                Some(moved) => moved_bases(moved, &queued.id),
                None => {
                    let mut bases = Bases::fresh();
                    bases.copy_of = Some(original.clone());
                    bases.placement_due = true;
                    bases.edges_due = !bytes_item;
                    bases.add_sent(
                        Generation {
                            bytes: Some(file.hash.clone()),
                            read_back: true,
                            ..Generation::sent(&queued.id, 0, file.line, false)
                        },
                        None,
                    );
                    (bases, file.hash.clone())
                }
            };
            state::journal_clear(tx, &bound.path, &bound.item_id)?;
            state::bind(
                tx,
                &state::Bound {
                    path: file.key.clone(),
                    item_id: copy_id.clone(),
                    identity: file.recorded_mark(),
                    volume: file.volume.clone(),
                    content_hash,
                    presentation,
                    blob,
                    written_hash: None,
                    links: Vec::new(),
                    embeds: Vec::new(),
                    lines: Vec::new(),
                    edit_line: None,
                    held: None,
                    writes: state::Writes {
                        save: 1,
                        ..state::Writes::default()
                    },
                    bases,
                },
            )
        };
        let made = if bytes_item {
            let source = file
                .source
                .as_deref()
                .ok_or_else(|| CoreError::Io("file not captured".into()))?;
            self.core
                .create_conflicted_file_copy(&file.path, source, &draft, &original, bind)
        } else {
            self.core.create_conflicted_copy(&draft, &original, bind)
        };
        match made {
            Err(error) if local_admission_refusal(&error) => {
                self.hold_judged(bound, file, Hold::CopyRefused(error.to_string()))?;
                return Ok(false);
            }
            other => other?,
        };
        if !unmade.is_empty() {
            flagged.push(unmade_flag(
                &file.key,
                &unmade,
                recorded.as_ref(),
                (file.line, true),
            ));
        }
        #[cfg(debug_assertions)]
        crate::fault::hold(|| format!("folder-copy-bound:{}", file.key));
        super::landing::crash_if_named(&file.path, "crash-after-copy-bound");
        self.place_copies()?;
        Ok(true)
    }

    /// folder-files/unproven-copy-edges: adds the edge lines of each file bound to a copy that has landed since, against the edges the copy holds then.
    pub(super) fn add_copy_edges(&self, flagged: &mut Vec<Flagged>) -> Result<bool> {
        let due: Vec<state::Bound> = state::bound_to_copies(&*self.core.conn()?)?
            .into_iter()
            .filter(|bound| bound.bases.edges_due)
            .collect();
        if due.is_empty() {
            return Ok(false);
        }
        let (catalog, edge_types) = self.edge_catalog()?;
        let (catalog, edge_types) = (&catalog, &edge_types);
        let mut queued = false;
        for bound in due {
            if super::lines::text_held(&*self.core.conn()?, &bound)? {
                continue;
            }
            // The answer to the copy's create carries the edges the server copied from the original, which an add must not repeat.
            if self
                .core
                .get(&bound.item_id)?
                .is_none_or(|copy| copy.version == 0)
            {
                continue;
            }
            // Bytes the binding does not record are left for the scan; the flag stays until the lines are queued from recorded bytes.
            let Some(file) = self.read_now(&bound.path, edge_types)? else {
                continue;
            };
            if file.unreadable.is_some() || file.hash != bound.content_hash {
                continue;
            }
            queued |=
                self.queue_judged_edges(&file, &bound.item_id, catalog, edge_types, flagged)?;
            let conn = self.core.conn()?;
            if let Some(mut now) = state::bound_at(&conn, &bound.path)?
                && now.item_id == bound.item_id
            {
                now.bases.edges_due = false;
                state::bind(&conn, &now)?;
            }
        }
        Ok(queued)
    }

    /// `folder-setup/restored-disproven-stops`: whether the copy holds the version the file was last known as with other content, or holds none that high, as after a restore.
    pub(super) fn disproven(&self, bound: &state::Bound, item: &Item) -> Result<bool> {
        if bound.unproven() {
            return Ok(false);
        }
        let Some(known) = bound.bases.last_known() else {
            return Ok(false);
        };
        if known.version > item.version {
            return Ok(true);
        }
        // Only content the folder wrote from the copy is compared: an answer's fingerprint is the server's word, not the copy's.
        if known.version < item.version
            || known.fingerprint.is_none()
            || known.how != super::bases::How::Written
        {
            return Ok(false);
        }
        let conn = self.core.conn()?;
        // Under an untaken create the copy's row is the create, never server content.
        if !crate::store::untaken_creates_for_item(&conn, &item.id)?.is_empty() {
            return Ok(false);
        }
        let held = super::bases::print_at(&conn, &item.id, item.version)?;
        Ok(held.is_some() && held != known.fingerprint)
    }

    /// Whether the create that asks for the file's copy is gone from the queue with no answer, as a withdrawal leaves it.
    fn copy_withdrawn(&self, bound: &state::Bound) -> Result<bool> {
        let conn = self.core.conn()?;
        if bound.bases.held.is_empty()
            || bound
                .bases
                .held
                .iter()
                .any(|generation| !generation.is_sent())
        {
            return Ok(false);
        }
        for write in bound.bases.sent_writes() {
            if crate::store::queued_write(&conn, &write)?.is_some()
                || crate::store::restored::answer_of(&conn, &write)?.is_some()
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Places each pending conflicted copy a file is bound to that has no placement in this folder yet.
    fn place_copies(&self) -> Result<bool> {
        let mut placed = false;
        let copies = state::bound_to_copies(&*self.core.conn()?)?;
        let withheld = self.refused_placements()?;
        for bound in copies {
            if bound.held.is_none() && self.copy_withdrawn(&bound)? {
                self.hold_withdrawn_copy(
                    &bound,
                    (&bound.path, bound.identity.clone(), &bound.content_hash),
                )?;
                continue;
            }
            // folder-files/unproven-copy-placed: placed by `place_landed_copies` once it lands.
            if bound.bases.placement_due
                || bound.held.is_some()
                || !crate::store::item_held(&*self.core.conn()?, &bound.item_id)?
                || self.placement(&bound.item_id)?.is_some()
            {
                continue;
            }
            placed |= self.place(&bound.item_id, &bound.path, &withheld)?;
        }
        Ok(placed)
    }

    /// folder-files/id-checkout: an unbound file naming an item no other file here is bound to is held until the folder judges it.
    pub(super) fn hold_unbound(
        &self,
        item_id: &str,
        file: &Scanned,
        (catalog, edge_types, names): (&Catalog, &EdgeTypes, &OnceCell<Names>),
        work: &mut Vec<super::EdgeWork>,
        flagged: &mut Vec<Flagged>,
    ) -> Result<()> {
        let held = state::Bound {
            path: file.key.clone(),
            item_id: item_id.to_string(),
            identity: file.recorded_mark(),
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
            writes: state::Writes {
                beside: self.replaced_at(&file.key, item_id)?,
                ..state::Writes::default()
            },
            bases: Bases::fresh(),
        };
        // folder-files/unproven-same-adopted: decided here when the copy shows it, with no history to read.
        if let Some(item) = self.core.get(item_id)?
            && file.unreadable.is_none()
            && !crate::store::item_waits(&*self.core.conn()?, item_id)?
            && self.shows(&item, file, catalog, edge_types, names)?
        {
            let print = super::bases::print_at(&*self.core.conn()?, &item.id, item.version)?;
            self.bind_judged(
                &held,
                file,
                &item,
                (item.version, print),
                None,
                (catalog, edge_types, names),
                flagged,
            )?;
            // With no line recorded, the edge lines it holds only add.
            let bound = state::bound_at(&*self.core.conn()?, &file.key)?;
            work.push(self.edge_work(file, item_id, bound.as_ref())?);
            return Ok(());
        }
        state::bind(&*self.core.conn()?, &held)?;
        flagged.push(Flagged::of(&file.key, &Hold::BaseUnproven));
        Ok(())
    }

    /// folder-files/unproven-copy-withdrawn: a file whose copy was withdrawn goes back to its original, held.
    pub(super) fn hold_withdrawn_copy(
        &self,
        bound: &state::Bound,
        (path, identity, hash): (&str, Option<String>, &str),
    ) -> Result<()> {
        let Some(original) = bound.bases.copy_of.clone() else {
            return Ok(());
        };
        let mut conn = self.core.conn()?;
        let tx = conn.transaction()?;
        state::journal_clear(&tx, &bound.path, &bound.item_id)?;
        Self::unbind_item_at(&tx, &bound.path, &bound.item_id)?;
        state::end_carried(&tx, &bound.item_id)?;
        state::bind(
            &tx,
            &state::Bound {
                path: path.to_string(),
                item_id: original,
                identity,
                volume: bound.volume.clone(),
                content_hash: hash.to_string(),
                presentation: None,
                blob: None,
                written_hash: None,
                links: Vec::new(),
                embeds: Vec::new(),
                lines: Vec::new(),
                edit_line: None,
                held: Some(Hold::CopyWithdrawn),
                writes: state::Writes::default(),
                bases: Bases::fresh(),
            },
        )?;
        tx.commit()?;
        Ok(())
    }
}

// folder-files/unproven-adds-taken-out
fn tag_taken_out(recorded: Option<&shown::TagRecord>, line: Option<i64>, tag: &String) -> bool {
    recorded.is_some_and(|recorded| !recorded.makes(line, tag))
}

// folder-files/unproven-adds-taken-out-flagged: `copy` where the file becomes or is bound to a conflicted copy and names its original.
fn unmade_flag(
    path: &str,
    tags: &[String],
    recorded: Option<&shown::TagRecord>,
    (line, copy): (Option<i64>, bool),
) -> Flagged {
    let unsent = match recorded {
        _ if copy => Unsent::Original,
        Some(recorded) if recorded.at(line).is_some() => Unsent::Changed,
        _ => Unsent::of(line, recorded.map(shown::TagRecord::line)),
    };
    let unmade: Vec<Unmade> = tags
        .iter()
        .map(|tag| Unmade::Add(format!("the tag “{tag}”")))
        .collect();
    Flagged {
        path: path.to_string(),
        flag: "behind",
        reason: unsent.flag(&unmade).unwrap_or_default(),
        item: None,
        over_limit: false,
    }
}
