use std::collections::{BTreeMap, BTreeSet};

use rusqlite::Connection;

use super::bases::{Bases, Generation, Mapped};
use super::basing;
use super::embeds;
use super::lines::{Unmade, Unsent};
use super::state::Field;
use super::{
    BoundFiles, Catalog, CoreError, Draft, EdgeTypes, EdgeWork, Edit, FILE_TYPE, Flagged, Folder,
    HashSet, Hold, Item, ItemState, Kept, Map, Names, Path, Resolver, Result, Retitle, Scanned,
    Settings, Tags, Value, blank, bytes_of, bytes_type, carries_frontmatter, document, executable,
    fields, held_until_reread, identity, landing, local_admission_refusal, name_of, names,
    placement, pull, removal_holds, shown, state, state_conflict, title_of,
};
use crate::model::{QueuedWrite, WriteKind};

fn named_item<'a>(queued: &'a QueuedWrite, key: &str) -> Result<&'a str> {
    queued
        .item_id
        .as_deref()
        .ok_or_else(|| CoreError::Invalid(format!("the create queued for {key} names no item")))
}

// The version read before the transaction that queues the edit, which another client's edit can pass meanwhile.
const AS_READ: crate::Based = crate::Based::AsRead;

fn queue_archive(tx: &Connection, item_id: &str) -> Result<QueuedWrite> {
    let made = crate::store::item_by_id(tx, item_id)?
        .ok_or_else(|| CoreError::Invalid(format!("{item_id} is not a row this copy holds")))?;
    crate::write::queue_transition(
        tx,
        &made,
        WriteKind::TransitionItem,
        ItemState::Archived,
        Some(ItemState::Active),
        "{}",
    )
}

fn record_refused_state(
    file: &Scanned,
    state: ItemState,
    error: &CoreError,
    writes: &mut state::Writes,
    flagged: &mut Vec<Flagged>,
) {
    let refused = state::Refused::by_copy(state::Change::State(state), writes.save, error);
    flagged.push(Flagged {
        path: file.key.clone(),
        flag: if removal_holds(error) {
            "waiting"
        } else {
            "refused"
        },
        reason: refused.reason.clone(),
        item: None,
        over_limit: false,
    });
    writes.keep_refused(refused);
}

#[derive(Debug, Default)]
struct OwnChanges {
    r#type: Option<String>,
    tier: Option<crate::model::Tier>,
    added: Vec<String>,
    removed: Vec<String>,
    state: Option<ItemState>,
    occurred_at: Option<String>,
}

impl OwnChanges {
    fn is_empty(&self) -> bool {
        self.r#type.is_none()
            && self.tier.is_none()
            && self.added.is_empty()
            && self.removed.is_empty()
            && self.state.is_none()
            && self.occurred_at.is_none()
    }

    fn lines(&self) -> impl Iterator<Item = Field> {
        let changed = [
            self.r#type.is_some(),
            self.tier.is_some(),
            self.occurred_at.is_some(),
        ];
        let lines = Field::OWN.into_iter().zip(changed);
        lines.filter_map(|(line, changed)| changed.then_some(line))
    }
}

/// A version a save is based on, with the fingerprint it names.
#[derive(Debug, Clone, PartialEq)]
struct Base {
    version: i64,
    print: Option<String>,
    /// The record's generation it was found as.
    on: Option<i64>,
}

/// folder-documents/version-record-base: what a save is based on, from the file's record.
#[derive(Debug, Clone, PartialEq)]
enum Standing {
    /// The copy's version: a whole replace.
    Current(Base),
    /// On a write from the file not yet answered, queued behind it on the copy's version.
    Waiting,
    /// An older generation: a merge on it.
    Behind(Base),
    /// folder-documents/version-unknown-base: the last generation, for a buffer with no line.
    Lineless(Base),
    /// The latest generation, whose item the file does not show in full: what the save changes of what the file shows.
    Apart(Base),
    /// No generation the buffer can have been read from, or the one found is not the server's.
    Unproven(Option<Generation>),
}

impl Standing {
    fn base(&self) -> Option<&Base> {
        match self {
            Standing::Current(base)
            | Standing::Behind(base)
            | Standing::Lineless(base)
            | Standing::Apart(base) => Some(base),
            Standing::Waiting | Standing::Unproven(_) => None,
        }
    }
}

/// The standing of a save of a bound file carrying `line`, against `held` and its fingerprint `print`.
fn standing_of(
    bases: &Bases,
    (line, names_original): (Option<i64>, bool),
    held: &Item,
    print: Option<&str>,
    withheld: bool,
) -> Standing {
    let mapped = match line {
        Some(line) if names_original => bases.for_original_line(line),
        Some(line) => bases.for_line(line),
        None => bases.for_no_line(),
    };
    let generation = match mapped {
        Mapped::Waiting => return Standing::Waiting,
        Mapped::Unknown => return Standing::Unproven(None),
        Mapped::Identified(generation) => generation,
    };
    let base = Base {
        version: generation.version,
        print: generation.fingerprint.clone(),
        on: Some(generation.seq),
    };
    // Both prints are worked out here from content, so they compare even where the server answers none.
    let same_print = match (generation.fingerprint.as_deref(), print) {
        (Some(recorded), Some(held)) => recorded == held,
        (None, _) => withheld,
        (Some(_), None) => false,
    };
    let current = generation.version == held.version && same_print;
    let unproven = generation.version > held.version
        || generation.version == held.version && !same_print
        || generation.fingerprint.is_none() && !withheld
        || line.is_some_and(|line| bases.dead.contains(&line)) && !current;
    if unproven {
        return Standing::Unproven(Some(generation.clone()));
    }
    match line {
        _ if !generation.apart.is_empty() => Standing::Apart(base),
        None => Standing::Lineless(base),
        Some(_) if current => Standing::Current(base),
        Some(_) => Standing::Behind(base),
    }
}

/// The checkout by the file's id line, for a file no binding holds.
fn unbound_standing(line: Option<i64>, held: &Item, print: Option<String>) -> Standing {
    match line {
        Some(line) if line == held.version => Standing::Current(Base {
            version: line,
            print,
            on: None,
        }),
        Some(line) if line < held.version => Standing::Behind(Base {
            version: line,
            print: None,
            on: None,
        }),
        _ => Standing::Waiting,
    }
}

// An edit a save queued, and the `seq` of the generation it was based on.
type Sent = (Generation, Option<i64>);

fn sent_in(
    save: i64,
    queued: impl IntoIterator<Item = (String, Option<i64>)>,
) -> impl Iterator<Item = state::Queued> {
    queued.into_iter().map(move |(id, line)| state::Queued {
        id,
        save,
        line,
        default: false,
    })
}

fn recorded(bound: Option<&state::Bound>, sent: impl IntoIterator<Item = Sent>) -> Bases {
    let mut bases = bound.map_or_else(Bases::fresh, |bound| bound.bases.clone());
    bases.identified = None;
    for (generation, on) in sent {
        bases.add_sent(generation, on);
    }
    bases
}

/// folder-documents/version-record-base: a file first bound on the copy's version holds that generation.
fn first_record(standing: &Standing, file: &Scanned, sent: Vec<Sent>) -> Bases {
    let mut bases = Bases::fresh();
    let mut on = None;
    if let Standing::Current(base) = standing {
        bases.add_written(
            Generation {
                bytes: sent.is_empty().then(|| file.hash.clone()),
                read_back: true,
                ..Generation::written(base.version, base.print.clone(), file.line)
            },
            super::bases::Since::Nothing,
        );
        on = Some(bases.next);
    }
    for (generation, _) in sent {
        bases.add_sent(generation, on);
    }
    bases
}

/// A write queued from the file's bytes on disk.
fn sending(write: &str, version: i64, line: Option<i64>, bytes: &str) -> Generation {
    Generation {
        bytes: Some(bytes.into()),
        read_back: true,
        ..Generation::sent(write, version, line, false)
    }
}

struct OwnRead {
    changes: OwnChanges,
    // The record to keep where the save changed what it agrees.
    base: Option<shown::TagRecord>,
    flag: Option<String>,
    tags: Option<Vec<String>>,
    state: Option<ItemState>,
}

// folder-documents/old-buffer-tags: `taken_from_copy` is refused at any line (folder-files/unproven-copy-lines-taken-out).
// A buffer naming a copy's original only adds (folder-files/unproven-copy-tags-kept).
fn own_changes(
    lines: &fields::Lines,
    standing: &Standing,
    held: &Item,
    record: Option<&shown::TagRecord>,
    file_line: Option<i64>,
    (taken_from_copy, names_original): (&BTreeSet<String>, bool),
    asks_again: Option<&state::Bound>,
) -> OwnRead {
    let now = fields::Own::of(held);
    let proven = record.is_some_and(|record| record.at(file_line).is_some());
    let behind = match standing {
        Standing::Current(_) => !proven && file_line != Some(held.version),
        Standing::Waiting | Standing::Apart(_) => {
            !proven && !record.is_some_and(|record| record.asks(file_line))
        }
        Standing::Behind(_) | Standing::Lineless(_) | Standing::Unproven(_) => true,
    };
    let unproven = || match record {
        _ if names_original => Unsent::Original,
        Some(record) => Unsent::of(file_line, Some(record.line())),
        None => match file_line {
            Some(line) if line < held.version => Unsent::Behind,
            _ => Unsent::Unknown,
        },
    };
    // With no record, the fields that move the version stand as held, and no tag or state line is proven.
    let mut base = record.map_or(&now, shown::TagRecord::agreed).clone();
    let refused = |line: Field| asks_again.is_some_and(|bound| bound.writes.refuses(&line));
    if refused(Field::Type) {
        base.r#type.clone_from(&now.r#type);
    }
    if refused(Field::Tier) {
        base.tier = now.tier;
    }
    if refused(Field::OccurredAt) {
        base.occurred_at.clone_from(&now.occurred_at);
    }
    // folder-documents/refused-line-sent-again: a file with a refused line is never written, so it can't catch up with its item first.
    let sends = |line| !behind || refused(line);
    let mut changes = OwnChanges::default();
    let mut agreed = base.clone();
    let mut unsent = Vec::new();
    if let Some(named) = lines.r#type.clone()
        && named != base.r#type
        && sends(Field::Type)
    {
        agreed.r#type = named.clone();
        changes.r#type = (named != now.r#type).then_some(named);
    }
    if let Some(tier) = lines.tier
        && Some(tier) != base.tier
        && sends(Field::Tier)
    {
        agreed.tier = Some(tier);
        changes.tier = (Some(tier) != now.tier).then_some(tier);
    }
    if let Some(time) = lines.occurred_at.clone()
        && time != base.occurred_at
        && sends(Field::OccurredAt)
    {
        agreed.occurred_at = time.clone();
        changes.occurred_at = (time != now.occurred_at).then_some(time);
    }
    let saved = |agreed: fields::Own| {
        let changed = record.filter(|record| *record.agreed() != agreed);
        changed.map(|record| record.saved(agreed))
    };
    if behind {
        return OwnRead {
            changes,
            tags: lines.tags.clone(),
            state: lines.state,
            flag: unproven().flag(&differing(lines, &agreed)),
            base: saved(agreed),
        };
    }
    let none = BTreeSet::new();
    let (moved, states, dropped) = match record {
        Some(record) => (
            record.at(file_line),
            record.states_at(file_line),
            record.dropped(),
        ),
        None => (None, None, &none),
    };
    let tags = lines.tags.clone().unwrap_or_default();
    // As for edge lines, only a change the server does not already hold is judged.
    for tag in tags.iter().filter(|tag| !base.tags.contains(tag)) {
        if now.tags.contains(tag) {
            agreed.tags.push(tag.clone());
        } else if taken_from_copy.contains(tag) || !shown::makeable(moved, dropped, tag) {
            unsent.push(Unmade::Add(format!("the tag “{tag}”")));
        } else {
            agreed.tags.push(tag.clone());
            changes.added.push(tag.clone());
        }
    }
    for tag in base.tags.iter().filter(|tag| !tags.contains(tag)) {
        if !now.tags.contains(tag) {
            agreed.tags.retain(|held| held != tag);
        } else if names_original || !shown::removable(moved, tag) {
            unsent.push(Unmade::Remove(format!("the tag “{tag}”")));
        } else {
            agreed.tags.retain(|held| held != tag);
            changes.removed.push(tag.clone());
        }
    }
    agreed.tags.sort();
    let state = lines.state.unwrap_or(ItemState::Active);
    if state != base.state {
        if state == now.state {
            agreed.state = state;
        } else if names_original || states.is_none_or(|states| states.contains(&state)) {
            unsent.push(Unmade::state(state));
        } else {
            agreed.state = state;
            changes.state =
                matches!(now.state, ItemState::Active | ItemState::Archived).then_some(state);
        }
    }
    let why = match moved {
        Some(_) if !names_original => Unsent::Changed,
        _ => unproven(),
    };
    OwnRead {
        changes,
        tags: Some(tags),
        state: Some(state),
        base: saved(agreed),
        flag: why.flag(&unsent),
    }
}

// folder-documents/behind-flags-lines
fn differing(lines: &fields::Lines, shown: &fields::Own) -> Vec<Unmade> {
    let mut differ = Vec::new();
    if let Some(named) = lines
        .r#type
        .as_ref()
        .filter(|named| **named != shown.r#type)
    {
        differ.push(Unmade::Set("the type".into(), format!("“{named}”")));
    }
    if let Some(tier) = lines.tier.filter(|tier| Some(*tier) != shown.tier) {
        differ.push(Unmade::Set("the tier".into(), tier.as_str().into()));
    }
    if let Some(tags) = &lines.tags {
        for tag in tags.iter().filter(|tag| !shown.tags.contains(tag)) {
            differ.push(Unmade::Add(format!("the tag “{tag}”")));
        }
        for tag in shown.tags.iter().filter(|tag| !tags.contains(tag)) {
            differ.push(Unmade::Remove(format!("the tag “{tag}”")));
        }
    }
    if let Some(state) = lines.state.filter(|state| *state != shown.state) {
        differ.push(Unmade::state(state));
    }
    if let Some(time) = lines
        .occurred_at
        .as_ref()
        .filter(|time| **time != shown.occurred_at)
    {
        differ.push(Unmade::Set("the “occurred_at” time".into(), time.clone()));
    }
    differ
}

fn unsuited_type(r#type: &str, catalog: &Catalog) -> Option<String> {
    if crate::store::is_system(r#type) {
        return Some(format!(
            "{type} is written only through its own operation, never as a document"
        ));
    }
    if !catalog.known(r#type) {
        return Some(format!("{type} is not a type this copy holds"));
    }
    catalog
        .matches(FILE_TYPE, r#type)
        .then(|| format!("{type} is a file type, whose items are bytes rather than documents"))
}

pub(super) struct NewDocument {
    pub(super) draft: Draft,
    pub(super) read: fields::Read,
}

pub(super) fn new_document(
    key: &str,
    document: &document::Document,
    (settings, catalog, edge_types): (&Settings, &Catalog, &EdgeTypes),
) -> std::result::Result<NewDocument, Flagged> {
    let mut read = fields::read(&document.front, edge_types).unwrap_or_default();
    let r#type = read
        .lines
        .r#type
        .clone()
        .unwrap_or_else(|| settings.new_type(catalog));
    if let Some(reason) = unsuited_type(&r#type, catalog) {
        return Err(Flagged::of(key, &Hold::Refused(reason)));
    }
    let mut properties = std::mem::take(&mut read.properties);
    properties.insert(
        fields::body_field(catalog, &r#type).into(),
        Value::String(document.body.clone()),
    );
    for (field, value) in &settings.defaults.properties {
        properties.entry(field.clone()).or_insert(value.clone());
    }
    properties
        .entry(fields::title_field(catalog, &r#type))
        .or_insert(Value::String(title_of(key)));
    let draft = Draft {
        r#type,
        properties,
        tags: read
            .lines
            .tags
            .clone()
            .unwrap_or_else(|| settings.defaults.tags.clone()),
        tier: Some(read.lines.tier.unwrap_or_else(|| settings.new_tier())),
        occurred_at: read.lines.occurred_at.clone(),
        ..Default::default()
    };
    Ok(NewDocument { draft, read })
}

pub(super) fn file_item_draft(
    file: &Scanned,
    file_type: String,
    settings: &Settings,
    catalog: &Catalog,
) -> Draft {
    let mut properties = Map::new();
    properties.insert(
        fields::title_field(catalog, &file_type).into(),
        Value::String(name_of(&file.key).into()),
    );
    if file.executable == Some(true) {
        properties.insert(executable::FIELD.into(), Value::Bool(true));
    }
    if let Some(bytes) = &file.source {
        crate::name_bytes(
            &mut properties,
            catalog,
            &file_type,
            &crate::blob::Taken {
                hash: crate::blob::name_of(bytes),
                size: bytes.len() as u64,
            },
            &crate::blob::mime_type_for(&file.path, None),
        );
    }
    Draft {
        r#type: file_type,
        properties,
        tags: settings.defaults.tags.clone(),
        tier: Some(settings.new_tier()),
        ..Default::default()
    }
}

pub(super) fn admission_hold(catalog: &Catalog, key: &str, draft: &Draft) -> Option<Flagged> {
    match crate::check_create(catalog, draft) {
        Err(error) if local_admission_refusal(&error) => {
            Some(Flagged::of(key, &Hold::refused_locally(&error)))
        }
        _ => None,
    }
}

impl Folder {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn queue_create(
        &self,
        file: &Scanned,
        (settings, embedded): (&Settings, bool),
        catalog: &Catalog,
        edge_types: &EdgeTypes,
        withheld: &placement::Withheld,
        work: &mut Vec<EdgeWork>,
        flagged: &mut Vec<Flagged>,
    ) -> Result<bool> {
        let file_type = self
            .file_type_of(&file.path, settings, catalog)
            .or_else(|| embedded.then(|| bytes_type(&file.path, catalog)).flatten());
        if let Some(file_type) = file_type {
            self.queue_create_file(file, file_type, settings, catalog, withheld, flagged)?;
            return Ok(true);
        }
        let document = file.document();
        let NewDocument { draft, read } =
            match new_document(&file.key, &document, (settings, catalog, edge_types)) {
                Ok(made) => made,
                Err(held) => {
                    flagged.push(held);
                    return Ok(false);
                }
            };
        let mut taken = false;
        let mut refused_edges = Vec::new();
        let created = self
            .core
            .write_create(&draft, crate::Body::Folder, |tx, created| {
                taken = true;
                let item_id = named_item(created, &file.key)?;
                Self::record_made_outside(
                    tx,
                    item_id,
                    read.lines.state.unwrap_or(ItemState::Active),
                    settings,
                )?;
                let mut writes = state::Writes {
                    save: 1,
                    awaited: embeds::every_awaited(&file.key, &document.body),
                    ..state::Writes::default()
                };
                if read.lines.state == Some(ItemState::Archived) {
                    writes.queued.push(state::Queued {
                        id: queue_archive(tx, item_id)?.id,
                        save: writes.save,
                        line: None,
                        default: false,
                    });
                }
                // Before the links: a link naming a default's target must not add a second edge.
                Self::queue_default_edges(
                    tx,
                    &file.key,
                    item_id,
                    settings,
                    Some((&document.front, edge_types)),
                    &mut refused_edges,
                )?
                .add_to(&mut writes);
                let form = Self::form_in(tx, item_id, &document, edge_types)?;
                self.place_in(tx, item_id, &file.key, form, withheld)?;
                let made_from = file.id.clone().filter(|named| named != item_id);
                // folder-files/id-line-names-other-note: a later save carries the line of the item it named.
                let line = file.line.filter(|_| made_from.is_some());
                let kept = Kept {
                    writes,
                    bases: Some(Bases {
                        made_from,
                        ..recorded(
                            None,
                            Some((sending(&created.id, 0, line, &file.hash), None)),
                        )
                    }),
                    ..Kept::default()
                };
                Self::bind_in(tx, file, item_id, Default::default(), Vec::new(), kept)
            });
        let created = match created {
            Err(error) if !taken && local_admission_refusal(&error) => {
                flagged.push(Flagged::of(&file.key, &Hold::refused_locally(&error)));
                return Ok(false);
            }
            other => other?,
        };
        flagged.append(&mut refused_edges);
        landing::crash_if_named(&file.path, "crash-after-item-made");
        let item_id = named_item(&created, &file.key)?;
        work.push(self.edge_work(file, item_id, None)?);
        Ok(true)
    }

    pub(super) fn place_refused(
        &self,
        conn: &Connection,
        item_id: &str,
        path: &str,
        form: Option<Value>,
        withheld: &placement::Withheld,
        writes: &mut state::Writes,
    ) -> Result<()> {
        match self.place_in(conn, item_id, path, form, withheld) {
            Err(error) if removal_holds(&error) => {
                let change = state::Change::InitialPlacement;
                writes.keep_refused(state::Refused::by_copy(change, writes.save, &error));
            }
            Ok(_) => writes
                .refused
                .retain(|r| r.change != state::Change::InitialPlacement),
            Err(error) => return Err(error),
        }
        Ok(())
    }

    /// The files to read again once a hold ends.
    pub(super) fn waiting_on_removals(&self) -> Result<Vec<String>> {
        let conn = self.core.conn()?;
        let mut paths = state::removal_waits(&conn)?;
        paths.extend(
            state::records_refused(&conn)?
                .into_iter()
                .map(|record| record.bound)
                .filter(|bound| bound.writes.refused.iter().any(super::held_by_removal))
                .map(|bound| bound.path),
        );
        paths.sort();
        paths.dedup();
        Ok(paths)
    }

    /// Sends a state a hold refused once it ends, or drops it where the item is there already or gone.
    pub(super) fn settle_held_states(&self) -> Result<()> {
        let records = state::records_refused(&*self.core.conn()?)?;
        for mut record in records {
            let bound = &mut record.bound;
            let Some(refused) = bound
                .writes
                .refused
                .iter()
                .find(|refused| {
                    matches!(refused.change, state::Change::State(_))
                        && super::held_by_removal(refused)
                })
                .cloned()
            else {
                continue;
            };
            let state::Change::State(wanted) = refused.change else {
                continue;
            };
            if self.core.refuse_removing(&bound.item_id).is_err() {
                continue;
            }
            let held = self.core.get(&bound.item_id)?;
            let sent = match held {
                Some(held) if held.state != wanted => {
                    match self
                        .core
                        .transition_item_from(&bound.item_id, wanted, Some(held.state))
                    {
                        Ok(queued) => Some(Ok(queued.id)),
                        Err(error) if removal_holds(&error) => continue,
                        Err(error) if state_conflict(&error) => Some(Err(error)),
                        Err(error) => return Err(error),
                    }
                }
                _ => None,
            };
            bound.writes.refused.retain(|kept| *kept != refused);
            match sent {
                Some(Ok(id)) => bound.writes.queued.push(state::Queued {
                    id,
                    save: refused.save,
                    line: None,
                    default: false,
                }),
                Some(Err(error)) => bound.writes.keep_refused(state::Refused::by_copy(
                    refused.change,
                    refused.save,
                    &error,
                )),
                None => {}
            }
            record.keep(&*self.core.conn()?)?;
        }
        Ok(())
    }

    /// folder-files/new-file-outside-state-kept
    fn record_made_outside(
        conn: &Connection,
        item_id: &str,
        made: ItemState,
        settings: &Settings,
    ) -> Result<()> {
        if settings.holds_state(made) {
            return Ok(());
        }
        let mut outside = state::new_outside_state(conn)?;
        outside.push(item_id.to_string());
        state::set_new_outside_state(conn, &outside)
    }

    fn queue_create_file(
        &self,
        file: &Scanned,
        file_type: String,
        settings: &Settings,
        catalog: &Catalog,
        withheld: &placement::Withheld,
        flagged: &mut Vec<Flagged>,
    ) -> Result<()> {
        let draft = file_item_draft(file, file_type, settings, catalog);
        let source = file
            .source
            .as_deref()
            .ok_or_else(|| CoreError::Io("file not captured".into()))?;
        let mut refused_edges = Vec::new();
        self.core
            .create_file_item_from(&file.path, source, &draft, |tx, created| {
                let item_id = named_item(created, &file.key)?;
                let mut kept = Kept {
                    bytes: true,
                    blob: Some(crate::blob::name_of(source)),
                    bases: Some(recorded(
                        None,
                        Some((sending(&created.id, 0, None, &file.hash), None)),
                    )),
                    ..Kept::default()
                };
                Self::record_made_outside(tx, item_id, ItemState::Active, settings)?;
                Self::queue_default_edges(
                    tx,
                    &file.key,
                    item_id,
                    settings,
                    None,
                    &mut refused_edges,
                )?
                .add_to(&mut kept.writes);
                self.place_in(tx, item_id, &file.key, None, withheld)?;
                Self::bind_in(tx, file, item_id, Default::default(), Vec::new(), kept)
            })?;
        flagged.append(&mut refused_edges);
        landing::crash_if_named(&file.path, "crash-after-item-made");
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn queue_update(
        &self,
        item_id: &str,
        bound: Option<&state::Bound>,
        file: &Scanned,
        retitle: Option<&Retitle>,
        catalog: &Catalog,
        edge_types: &EdgeTypes,
        work: &mut Vec<EdgeWork>,
        flagged: &mut Vec<Flagged>,
    ) -> Result<bool> {
        let Some(held) = self.core.get(item_id)? else {
            return Err(CoreError::Invalid(format!(
                "{} is {item_id}, which this copy stopped holding during the scan; \
                 the file is left as it is and nothing is queued for it",
                file.key
            )));
        };
        if bytes_of(&held, catalog).is_some()
            && let Some(bound) = bound
        {
            return self.queue_update_file(bound, file, &held, catalog, edge_types, flagged);
        }
        let document = file.document();
        let named = bound.and_then(|bound| {
            self.named_title(
                bound,
                file,
                &document,
                fields::title_field(catalog, &held.r#type),
            )
        });
        let read = fields::read(&document.front, edge_types).unwrap_or_default();
        let (print, withheld) = {
            let conn = self.core.conn()?;
            (
                super::bases::print_at(&conn, item_id, held.version)?,
                crate::store::fingerprints_withheld(&conn)?,
            )
        };
        let standing = match bound {
            Some(bound) => standing_of(
                &bound.bases,
                (
                    file.line,
                    file.id
                        .as_deref()
                        .is_some_and(|id| bound.bases.still_names(id)),
                ),
                &held,
                print.as_deref(),
                withheld,
            ),
            None => unbound_standing(file.line, &held, print.clone()),
        };
        let shows_latest = matches!(standing, Standing::Waiting | Standing::Apart(_));
        let standing = match standing {
            Standing::Waiting if file.line == Some(held.version) => Standing::Current(Base {
                version: held.version,
                print: print.clone(),
                on: None,
            }),
            other => other,
        };
        // folder-files/unproven-held: a held file stays held through later saves until it is judged.
        let standing = match bound {
            Some(bound) if bound.unproven() && !matches!(standing, Standing::Unproven(_)) => {
                Standing::Unproven(None)
            }
            _ => standing,
        };
        if let (Some(bound), Standing::Unproven(identified)) = (bound, &standing)
            && !bound.took(&file.hash)
        {
            self.hold_unproven(
                item_id,
                bound,
                file,
                &held,
                identified.clone(),
                catalog,
                edge_types,
                named.as_ref(),
            )?;
            let now = state::bound_at(&*self.core.conn()?, &file.key)?;
            if let Some(hold) = now.as_ref().and_then(|now| now.held.as_ref()) {
                flagged.push(Flagged::of(&file.key, hold));
            }
            return Ok(false);
        }
        let names_original = bound
            .is_some_and(|bound| bound.bases.copy_of.is_some() && bound.bases.copy_of == file.id);
        let record = shown::shown(&*self.core.conn()?, item_id)?.unwrap_or_default();
        // folder-files/unproven-copy-tags-kept: a buffer naming a copy's original is judged against what the copy keeps of the original's record.
        let (tags, taken_from_copy) = match names_original {
            true => (
                record.original_tags,
                record
                    .tags
                    .map(|own| own.dropped().clone())
                    .unwrap_or_default(),
            ),
            false => (record.tags, BTreeSet::new()),
        };
        let asks_again = bound.filter(|bound| {
            let shown = bound.presentation.as_ref();
            bound.content_hash == state::UNTAKEN
                || shown.is_some_and(|shown| *shown.front() != document.front)
        });
        let own = own_changes(
            &read.lines,
            &standing,
            &held,
            tags.as_ref(),
            file.line,
            (&taken_from_copy, names_original),
            asks_again,
        );
        if let Some(reason) = &own.flag {
            flagged.push(Flagged {
                path: file.key.clone(),
                flag: "behind",
                reason: reason.clone(),
                item: None,
                over_limit: false,
            });
        }
        let changes = own.changes;
        // folder-documents/refused-line-alone
        let (alone, beside): (Vec<Field>, Vec<Field>) = changes
            .lines()
            .partition(|line| bound.is_some_and(|bound| bound.writes.refuses(line)));
        let mut properties = read.properties;
        // The text, where the type that goes alone keeps it in another property.
        let mut moved = Map::new();
        let body = Value::String(document.body.clone());
        let into = fields::body_field(catalog, changes.r#type.as_deref().unwrap_or(&held.r#type));
        let from = fields::body_field(catalog, &held.r#type);
        if into != from && properties.get(into).is_none_or(blank) {
            match alone.contains(&Field::Type) {
                true => moved.insert(into.into(), body.clone()),
                false => properties.insert(into.into(), body.clone()),
            };
        }
        properties.insert(from.into(), body);
        // A title line left as it was is no edit, whatever title the item holds now.
        let deferred = match retitle {
            Some(retitle) => document
                .front
                .get(&retitle.field)
                .filter(|shown| shown.as_str() != Some(retitle.title.as_str()))
                .map(|shown| state::DeferredTitle {
                    field: retitle.field.clone(),
                    shown: shown.clone(),
                }),
            None => bound
                .and_then(|bound| bound.writes.deferred_title.clone())
                .filter(|deferred| document.front.get(&deferred.field) == Some(&deferred.shown)),
        };
        if let Some(retitle) = retitle {
            properties.insert(retitle.field.clone(), Value::String(retitle.title.clone()));
        } else if let Some(deferred) = &deferred {
            let named = Field::Property(deferred.field.clone());
            match bound.is_some_and(|bound| bound.writes.refuses(&named)) {
                true => properties.insert(deferred.field.clone(), title_of(&file.key).into()),
                false => properties.shift_remove(&deferred.field),
            };
        }
        let changed = match bound {
            Some(bound) if shows_latest => basing::changed(
                &*self.core.conn()?,
                &basing::Save {
                    bound,
                    path: &file.key,
                    item: &held,
                    now: &properties,
                    line: file.line,
                    retitled: retitle.map(|retitle| retitle.field.as_str()),
                },
                (catalog, edge_types),
            )?,
            _ => None,
        };
        // A save nothing takes leaves what it changed to the next one.
        let mut owed = changed
            .as_ref()
            .map(basing::Changed::owed)
            .unwrap_or_default();
        let owing = bound.filter(|_| changed.is_some()).map(|bound| {
            let mut bound = bound.clone();
            bound.bases.owe(owed.clone());
            bound
        });
        let changed = changed.filter(|changed| changed.apart);
        let whole = changed.is_none() && matches!(standing, Standing::Current(_));
        if whole {
            for (field, value) in &held.properties {
                let left = deferred.as_ref().is_some_and(|title| title.field == *field);
                if left || !fields::carried(field, value, edge_types)? {
                    properties
                        .entry(field.clone())
                        .or_insert_with(|| value.clone());
                }
            }
        }
        if let Err(error) = marfa_rules::validation::property_names(&properties) {
            let held_for = Hold::RefusedLocally(error.to_string());
            flagged.push(Flagged::of(&file.key, &held_for));
            return self
                .bind_held(
                    file,
                    item_id,
                    owing.as_ref().or(bound),
                    held_for,
                    named.as_ref(),
                )
                .map(|()| false);
        }
        let mut effective_properties = catalog.projected_properties(
            changes.r#type.as_deref().unwrap_or(&held.r#type),
            &properties,
            whole,
        );
        for (field, value) in &properties {
            if value.is_null() && held.properties.get(field).is_some_and(Value::is_null) {
                effective_properties.insert(field.clone(), Value::Null);
            }
        }
        let unchanged = (!whole || effective_properties.len() == held.properties.len())
            && effective_properties.iter().all(|(field, value)| {
                held.properties
                    .get(field)
                    .is_some_and(|held| marfa_rules::number::same_value(value, held))
            });
        let sends_none = match &changed {
            Some(changed) => changed.is_empty(),
            None => unchanged,
        };
        let in_step = sends_none && changes.is_empty()
            || bound.is_some_and(|bound| {
                bound.took(&file.hash)
                    && !held_until_reread(bound)
                    && !(changed.is_some() && retitle.is_some())
            });
        let mut writes = bound.map(|bound| bound.writes.clone()).unwrap_or_default();
        let fresh = bound.is_none_or(|bound| !bound.took(&file.hash));
        if fresh {
            writes.save += 1;
        }
        writes.deferred_title = deferred;
        writes.awaited = embeds::every_awaited(&file.key, &document.body);
        let save = writes.save;
        let mut queued: Vec<(String, Option<i64>)> = Vec::new();
        let left = changed.as_ref().map(|changed| changed.left.clone());
        let mut removed: Vec<state::Line> = Vec::new();
        let mut edits = Vec::new();
        if !in_step {
            if let Some(reason) = changes
                .r#type
                .as_deref()
                .and_then(|to| unsuited_type(to, catalog))
            {
                let held_for = if changes
                    .r#type
                    .as_deref()
                    .is_some_and(|to| !catalog.known(to))
                {
                    Hold::RefusedLocally(reason)
                } else {
                    Hold::Refused(reason)
                };
                flagged.push(Flagged::of(&file.key, &held_for));
                return self
                    .bind_held(
                        file,
                        item_id,
                        owing.as_ref().or(bound),
                        held_for,
                        named.as_ref(),
                    )
                    .map(|()| false);
            }
            // Checked before the edit is queued, so a refused tag leaves no write half queued. The server takes tag writes one at a time, removals before adds, so count as they will leave the item.
            let kept: HashSet<&str> = held
                .tags
                .iter()
                .map(String::as_str)
                .filter(|tag| !changes.removed.iter().any(|removed| removed == tag))
                .collect();
            let mut after = kept.clone();
            after.extend(changes.added.iter().map(String::as_str));
            if let Err(error) = marfa_rules::validation::tags(&changes.added)
                .and_then(|()| marfa_rules::validation::tag_count(kept.len(), after.len()))
                .map_err(CoreError::from)
            {
                let held_for = Hold::refused_locally(&error);
                flagged.push(Flagged::of(&file.key, &held_for));
                return self
                    .bind_held(
                        file,
                        item_id,
                        owing.as_ref().or(bound),
                        held_for,
                        named.as_ref(),
                    )
                    .map(|()| false);
            }
            let first = !sends_none || !beside.is_empty();
            if first || !alone.is_empty() {
                edits = match changed {
                    Some(changed) => {
                        let lines = (!beside.is_empty(), alone.len());
                        changed.edits(&held, print.as_deref(), lines)
                    }
                    None => {
                        let base = standing.base().map_or((held.version, None), |base| {
                            (base.version, base.print.clone())
                        });
                        let apart = alone.iter().map(|_| Map::new());
                        let sent = first.then_some(properties).into_iter().chain(apart);
                        sent.map(|sent| basing::Edited::on(base.clone(), sent))
                            .collect()
                    }
                };
                // Edges go before a retype: the server holds a retype to every edge still standing.
                if changes.r#type.is_some() && bound.is_some() {
                    let mut ids = Vec::new();
                    let mut resolver =
                        Resolver::new(&self.core, catalog, &BoundFiles, &crate::NEVER_STOPPED);
                    if let Err(error) = self.queue_edges(
                        &self.edge_work(file, item_id, bound)?,
                        edge_types,
                        catalog,
                        &mut resolver,
                        &mut ids,
                        Some(&mut removed),
                    ) && error.is_copy_wide()
                    {
                        return Err(error);
                    }
                    queued.extend(ids.into_iter().map(|id| (id, None)));
                }
            }
            #[cfg(debug_assertions)]
            if changes.state.is_some() {
                crate::fault::hold(|| format!("folder-state-decided:{item_id}"));
            }
        }
        #[cfg(debug_assertions)]
        crate::fault::hold(|| format!("folder-save-read:{item_id}"));
        // One transaction with the record of the file: a write the record does not name is answered with nobody to learn its base.
        let taken = self.core.queueing(|tx| {
            let mut sent: Vec<Sent> = Vec::new();
            let mut in_copies = BTreeMap::new();
            if in_step && let Some(retitle) = retitle {
                match Self::queue_title_in(tx, item_id, retitle, &retitle.title, file.line) {
                    Err(error) if local_admission_refusal(&error) => {
                        let held_for = Hold::refused_locally(&error);
                        flagged.push(Flagged::of(&file.key, &held_for));
                        return Self::bind_held_in(
                            tx,
                            file,
                            item_id,
                            bound,
                            held_for,
                            named.as_ref(),
                        )
                        .map(|()| false);
                    }
                    other => queued.extend(other?.map(|id| (id, None))),
                }
            }
            // A held file is read again at every pass, and would queue each time what the first read of these bytes did.
            let reread = !fresh && retitle.is_none();
            let before = queued.len();
            tx.execute_batch("SAVEPOINT folder_save")?;
            let rest = edits.len().saturating_sub(alone.len());
            let mut joined = false;
            for (at, mut edited) in edits.into_iter().enumerate() {
                let carries = |line: Field| match alone.iter().position(|alone| *alone == line) {
                    Some(nth) => at == rest + nth,
                    None => at == 0,
                };
                if at == rest {
                    if joined {
                        continue;
                    }
                    edited.properties.append(&mut moved);
                }
                let (base_version, mut base_print) = edited.base;
                let to = edited.copy.as_ref().map_or(item_id, |copy| &copy.item);
                if edited.copy.is_some() && base_print.is_none() {
                    base_print = super::bases::print_at(tx, to, base_version)?;
                }
                let mut edit = Edit {
                    properties: edited.properties,
                    base_version: Some(base_version),
                    replace_properties: whole && at < rest,
                    clear_properties: edited.clears,
                    r#type: changes.r#type.clone().filter(|_| carries(Field::Type)),
                    tier: changes.tier.filter(|_| carries(Field::Tier)),
                    occurred_at: (changes.occurred_at.clone())
                        .filter(|_| carries(Field::OccurredAt)),
                    ..Edit::default()
                };
                tx.execute_batch("SAVEPOINT folder_edit")?;
                let mut taken = crate::update_in(tx, to, &edit, AS_READ, crate::Body::Folder);
                // The item's type may not take what the type that goes alone asks for.
                if at < rest
                    && edited.copy.is_none()
                    && alone.contains(&Field::Type)
                    && taken.as_ref().is_err_and(local_admission_refusal)
                {
                    tx.execute_batch("ROLLBACK TO folder_edit")?;
                    edit.r#type.clone_from(&changes.r#type);
                    edit.properties.append(&mut moved);
                    joined = true;
                    taken = crate::update_in(tx, to, &edit, AS_READ, crate::Body::Folder);
                }
                let id = match taken {
                    Err(error) if local_admission_refusal(&error) => {
                        tx.execute_batch("ROLLBACK TO folder_edit; RELEASE folder_edit")?;
                        let held_for = Hold::refused_locally(&error);
                        flagged.push(Flagged::of(&file.key, &held_for));
                        if reread {
                            tx.execute_batch("ROLLBACK TO folder_save")?;
                            queued.truncate(before);
                            sent.clear();
                            in_copies.clear();
                        }
                        tx.execute_batch("RELEASE folder_save")?;
                        let kept = owing.as_ref().or(bound).map(|bound| {
                            let mut kept = bound.clone();
                            kept.lines.retain(|line| !removed.contains(line));
                            kept.writes.queued.extend(sent_in(save, queued.drain(..)));
                            for (generation, on) in sent.drain(..) {
                                kept.bases.add_sent(generation, on);
                            }
                            kept.bases.owe(std::mem::take(&mut owed));
                            kept.bases.owe(std::mem::take(&mut in_copies));
                            kept
                        });
                        return Self::bind_held_in(
                            tx,
                            file,
                            item_id,
                            kept.as_ref(),
                            held_for,
                            named.as_ref(),
                        )
                        .map(|()| false);
                    }
                    other => other?.id,
                };
                tx.execute_batch("RELEASE folder_edit")?;
                owed.retain(|field, _| {
                    !edit.properties.contains_key(field) && !edit.clear_properties.contains(field)
                });
                // folder-documents/version-record-base: an update names its base's fingerprint.
                if base_version > 0
                    && (withheld || base_print.is_some() || standing.base().is_some())
                {
                    let named = base_print.as_deref().filter(|_| !withheld);
                    crate::store::set_base_fingerprint(tx, &id, named)?;
                }
                if let Some(read) = edited.read {
                    let read = serde_json::json!({ "properties": read });
                    crate::store::record_read(tx, &id, &read)?;
                }
                if edited.copy.is_some() {
                    for (field, mut apart) in edited.apart {
                        if let Some(copy) = &mut apart.copy {
                            copy.sent = Some(id.clone());
                        }
                        in_copies.insert(field, apart);
                    }
                    queued.push((id, None));
                    continue;
                }
                let on = match standing.base() {
                    Some(base) if base.version == base_version => base.on,
                    _ => bound.and_then(|bound| bound.bases.base_of(Some(base_version))),
                };
                sent.push((
                    Generation {
                        apart: edited.apart,
                        ..sending(&id, base_version, file.line, &file.hash)
                    },
                    on,
                ));
                queued.push((id, Some(file.line.unwrap_or(0))));
            }
            tx.execute_batch("RELEASE folder_save")?;
            if !in_step {
                for tag in &changes.removed {
                    queued.push((crate::remove_tag_in(tx, item_id, tag)?.id, None));
                }
                for tag in &changes.added {
                    queued.push((crate::add_tag_in(tx, item_id, tag)?.id, None));
                }
                if let Some(state) = changes.state {
                    match crate::transition_in(
                        tx,
                        item_id,
                        WriteKind::TransitionItem,
                        state,
                        Some(held.state),
                        "{}",
                    ) {
                        Err(error) if state_conflict(&error) => {
                            record_refused_state(file, state, &error, &mut writes, flagged);
                        }
                        other => queued.push((other?.id, None)),
                    }
                }
            }
            writes.queued.extend(sent_in(save, queued));
            writes.refused.retain(|refused| match &refused.change {
                state::Change::AddTag(tag) => {
                    own.tags.as_ref().is_none_or(|tags| tags.contains(tag))
                }
                state::Change::RemoveTag(tag) => {
                    own.tags.as_ref().is_none_or(|tags| !tags.contains(tag))
                }
                state::Change::State(state) => own.state.is_none_or(|shown| shown == *state),
                state::Change::Edit
                | state::Change::Edge { .. }
                | state::Change::DefaultEdge { .. }
                | state::Change::InitialPlacement => true,
            });
            let (links, embeds, lines) = bound
                .map(|bound| {
                    (
                        bound.links.clone(),
                        bound.embeds.clone(),
                        bound.lines.clone(),
                    )
                })
                .unwrap_or_default();
            Self::bind_in(
                tx,
                file,
                item_id,
                (links, embeds),
                lines,
                Kept {
                    edit_line: bound.and_then(|bound| bound.edit_line),
                    tags: own.base.map(|base| match names_original {
                        true => Tags::Original(base),
                        false => Tags::Own(base),
                    }),
                    held: None,
                    writes,
                    named: named.clone(),
                    body: bound
                        .filter(|_| in_step)
                        .filter(|bound| bound.took(&file.hash))
                        .and_then(|bound| Some(bound.presentation.as_ref()?.body().to_string())),
                    bytes: false,
                    blob: bound.and_then(|bound| bound.blob.clone()),
                    bases: Some(match bound {
                        Some(_) => {
                            let none_sent = sent.is_empty();
                            let mut bases = recorded(bound, sent);
                            if let Some(left) = left.filter(|_| fresh && none_sent) {
                                bases.set_apart(left);
                            }
                            bases.owe(in_copies);
                            bases
                        }
                        None => first_record(&standing, file, sent),
                    }),
                },
            )?;
            Ok(true)
        })?;
        if !taken {
            return Ok(false);
        }
        work.push(self.edge_work(file, item_id, bound)?);
        Ok(!in_step)
    }

    /// folder-documents/version-buffer-identified: a save whose base is unproven is held, unless the file shows the copy's current item, which it then is bound as.
    #[allow(clippy::too_many_arguments)]
    fn hold_unproven(
        &self,
        item_id: &str,
        bound: &state::Bound,
        file: &Scanned,
        held: &Item,
        identified: Option<Generation>,
        catalog: &Catalog,
        edge_types: &EdgeTypes,
        named: Option<&(String, Option<Value>)>,
    ) -> Result<()> {
        let judging = bound.held == Some(Hold::BaseGone);
        if !judging && self.shows_current(held, file, bound, catalog, edge_types)? {
            let conn = self.core.conn()?;
            let mut bases = bound.bases.clone();
            bases.identified = None;
            bases.add_written(
                Generation {
                    bytes: Some(file.hash.clone()),
                    read_back: true,
                    ..Generation::written(
                        held.version,
                        super::bases::print_at(&conn, item_id, held.version)?,
                        file.line,
                    )
                },
                super::bases::Since::Nothing,
            );
            drop(conn);
            let kept = Kept {
                edit_line: bound.edit_line,
                tags: None,
                held: None,
                writes: bound.writes.clone(),
                named: named.cloned(),
                body: None,
                bytes: false,
                blob: bound.blob.clone(),
                bases: Some(bases),
            };
            return self.bind_scanned(
                file,
                item_id,
                (bound.links.clone(), bound.embeds.clone()),
                bound.lines.clone(),
                kept,
            );
        }
        let reason = if judging {
            Hold::BaseGone
        } else {
            Hold::BaseUnproven
        };
        let mut writes = bound.writes.clone();
        writes.save += 1;
        let mut bases = bound.bases.clone();
        if !judging {
            bases.identified = identified.map(Box::new);
        }
        self.bind_scanned(
            file,
            item_id,
            (bound.links.clone(), bound.embeds.clone()),
            bound.lines.clone(),
            Kept {
                edit_line: bound.edit_line,
                tags: None,
                held: Some(reason),
                writes,
                named: named.cloned(),
                body: None,
                bytes: bound.blob.is_some(),
                blob: bound.blob.clone(),
                bases: Some(bases),
            },
        )
    }

    /// Whether the file shows what the copy holds now, whatever its version line says.
    fn shows_current(
        &self,
        held: &Item,
        file: &Scanned,
        bound: &state::Bound,
        catalog: &Catalog,
        edge_types: &EdgeTypes,
    ) -> Result<bool> {
        if crate::store::item_waits(&*self.core.conn()?, &held.id)? {
            return Ok(false);
        }
        if let Some(blob) = bytes_of(held, catalog) {
            return Ok(file.source.as_deref().map(crate::blob::name_of).as_deref() == Some(blob));
        }
        let document = file.document();
        let names = Names::load(&*self.core.conn()?, catalog, &BoundFiles)?;
        let rendered = self.render(
            held,
            &file.key,
            file.line,
            catalog,
            edge_types,
            (&names, Some(&document), &bound.lines),
        )?;
        Ok(rendered.text.as_ref().is_ok_and(|text| {
            document::read(text)
                .presentation()
                .agrees(&document.presentation(), edge_types)
        }))
    }

    pub(super) fn renamed_title(
        &self,
        item_id: &str,
        bound: &state::Bound,
        file: &Scanned,
        shown: Option<&document::Document>,
        catalog: &Catalog,
    ) -> Result<Option<Retitle>> {
        let name = name_of(&file.key);
        if !carries_frontmatter(Path::new(&file.key))
            || marfa_rules::names::same(name_of(&bound.path), name)
        {
            return Ok(None);
        }
        let Some(held) = self.core.get(item_id)? else {
            return Ok(None);
        };
        if bytes_of(&held, catalog).is_some() {
            return Ok(None);
        }
        let field = fields::title_field(catalog, &held.r#type);
        let of_item = held.properties.get(field).and_then(Value::as_str);
        let title = match shown.and_then(|document| document.front.get(field)) {
            Some(line) => line.as_str(),
            None => of_item,
        };
        if title.is_some_and(|title| names::in_step(name, title)) {
            return Ok(None);
        }
        let shown = of_item.is_some_and(|title| names::in_step(name_of(&bound.path), title));
        #[cfg(debug_assertions)]
        crate::fault::hold(|| format!("folder-title-read:{item_id}"));
        Ok(Some(Retitle {
            r#type: held.r#type.clone(),
            field: field.to_string(),
            title: title_of(&file.key),
            held: held.properties.get(field).cloned(),
            shown,
            version: held.version,
        }))
    }

    pub(super) fn retitle_file(&self, file: &Scanned, retitle: &Retitle) -> Option<Scanned> {
        let document = file.document();
        let shown = document.front.get(&retitle.field)?;
        if shown.as_str() == Some(retitle.title.as_str()) {
            return None;
        }
        let mut front = document.front.clone();
        front.insert(retitle.field.clone(), Value::String(retitle.title.clone()));
        let text = document::write(&front, &document.body, Some(&document)).ok()?;
        let text = match file.text.strip_prefix(document::MARK) {
            Some(_) => format!("{}{text}", document::MARK),
            None => text,
        };
        let bytes = text.clone().into_bytes();
        let conn = self.core.conn().ok()?;
        self.land(
            &conn,
            &file.path,
            |written, _| std::io::Write::write_all(written, &bytes),
            |found| found.map(state::hash).as_deref() == Some(file.hash.as_str()),
        )
        .ok()?;
        drop(conn);
        let metadata = self.metadata(&file.path).ok();
        Some(Scanned {
            key: file.key.clone(),
            path: file.path.clone(),
            hash: state::hash(&bytes),
            mark: metadata
                .as_ref()
                .and_then(identity::of)
                .map(|found| found.key()),
            volume: file.volume.clone(),
            linked: metadata.as_ref().is_some_and(identity::hard_linked),
            born: metadata.as_ref().and_then(identity::born),
            id: file.id.clone(),
            line: file.line,
            unreadable: None,
            deferred: false,
            source: Some(bytes),
            executable: file.executable,
            folded: file.folded,
            text,
        })
    }

    pub(super) fn queue_title(
        &self,
        item_id: &str,
        retitle: &Retitle,
        title: &str,
        line: Option<i64>,
    ) -> Result<Option<String>> {
        self.core
            .queueing(|tx| Self::queue_title_in(tx, item_id, retitle, title, line))
    }

    fn queue_title_in(
        tx: &Connection,
        item_id: &str,
        retitle: &Retitle,
        title: &str,
        line: Option<i64>,
    ) -> Result<Option<String>> {
        if retitle
            .held
            .as_ref()
            .is_some_and(|held| held.as_str() == Some(title))
        {
            return Ok(None);
        }
        let mut properties = Map::new();
        properties.insert(retitle.field.clone(), Value::String(title.into()));
        let read_at = line.filter(|line| !retitle.shown && *line < retitle.version);
        let edit = Edit {
            properties,
            base_version: Some(read_at.unwrap_or(retitle.version)),
            ..Edit::default()
        };
        let written = crate::update_in(tx, item_id, &edit, AS_READ, crate::Body::Folder)?;
        Ok(Some(written.id))
    }

    fn named_title(
        &self,
        bound: &state::Bound,
        file: &Scanned,
        document: &document::Document,
        field: &str,
    ) -> Option<(String, Option<Value>)> {
        if bound.path != file.key || !carries_frontmatter(Path::new(&file.key)) {
            return None;
        }
        let title = document.front.get(field)?.as_str()?;
        let was = bound.presentation.as_ref()?.front().get(field);
        let shown = match was {
            Some(Value::String(was)) => Some(was.as_str()),
            Some(Value::Null) | None => None,
            Some(_) => return None,
        };
        (shown != Some(title) && self.follows_title(&file.key, shown, title))
            .then(|| (field.to_string(), was.cloned()))
    }

    pub(super) fn queue_update_file(
        &self,
        bound: &state::Bound,
        file: &Scanned,
        held: &Item,
        catalog: &Catalog,
        edge_types: &EdgeTypes,
        flagged: &mut Vec<Flagged>,
    ) -> Result<bool> {
        let (print, withheld) = {
            let conn = self.core.conn()?;
            (
                super::bases::print_at(&conn, &held.id, held.version)?,
                crate::store::fingerprints_withheld(&conn)?,
            )
        };
        let changed = bound.content_hash != file.hash;
        let standing = match standing_of(
            &bound.bases,
            (None, false),
            held,
            print.as_deref(),
            withheld,
        ) {
            Standing::Unproven(identified) => Standing::Unproven(identified),
            _ if bound.unproven() => Standing::Unproven(None),
            standing @ (Standing::Lineless(_) | Standing::Apart(_)) => {
                match bound.bases.for_no_line() {
                    Mapped::Identified(generation)
                        if bound.bases.put_back_collides(
                            generation,
                            held.version,
                            print.as_deref(),
                        ) =>
                    {
                        Standing::Unproven(Some(generation.clone()))
                    }
                    _ => standing,
                }
            }
            other => other,
        };
        if let Standing::Unproven(identified) = &standing
            && changed
        {
            self.hold_unproven(
                &held.id,
                bound,
                file,
                held,
                identified.clone(),
                catalog,
                edge_types,
                None,
            )?;
            let now = state::bound_at(&*self.core.conn()?, &file.key)?;
            if let Some(hold) = now.as_ref().and_then(|now| now.held.as_ref()) {
                flagged.push(Flagged::of(&file.key, hold));
            }
            return Ok(false);
        }
        let base = match &standing {
            _ if !changed => None,
            // The bytes the file last showed can be older than the item they were kept from or wait over.
            Standing::Waiting | Standing::Apart(_) => {
                basing::bytes_base(&*self.core.conn()?, bound, held, catalog)?
                    .map(|(version, print)| Base {
                        on: bound.bases.base_of(Some(version)),
                        version,
                        print,
                    })
                    .or_else(|| {
                        matches!(standing, Standing::Apart(_)).then(|| Base {
                            version: held.version,
                            print: print.clone(),
                            on: bound.bases.base_of(Some(held.version)),
                        })
                    })
            }
            _ => standing.base().cloned(),
        };
        let base_version = base.as_ref().map_or(held.version, |base| base.version);
        let mut edit = Edit {
            properties: Map::new(),
            base_version: Some(base_version),
            ..Edit::default()
        };
        let (old_name, new_name) = (name_of(&bound.path), name_of(&file.key));
        let title = fields::title_field(catalog, &held.r#type);
        let titled = held.properties.get(title).and_then(Value::as_str);
        if old_name != new_name
            && titled.is_some_and(|titled| {
                titled == old_name
                    || (!titled.trim().is_empty() && pull::new_name(held, catalog) == old_name)
            })
        {
            edit.properties
                .insert(title.into(), Value::String(new_name.into()));
        }
        if let Some(runs) = file.executable
            && executable::held(held) != runs
            && bound.bases.executable != Some(runs)
        {
            edit.properties
                .insert(executable::FIELD.into(), Value::Bool(runs));
        }
        // Read before the transaction, which holds the store.
        let blob = if changed {
            file.source.as_deref().map(crate::blob::name_of)
        } else {
            bound.blob.clone()
        };
        let apart = if !changed && bound.writes.refused_edit() {
            basing::bytes_apart(&*self.core.conn()?, bound, held, catalog)?
        } else {
            Default::default()
        };
        #[cfg(debug_assertions)]
        crate::fault::hold(|| format!("folder-save-read:{}", held.id));
        let record = |tx: &Connection, queued: Option<&QueuedWrite>| -> Result<()> {
            let sent = match queued {
                Some(queued) => {
                    if base_version > 0 && (withheld || base.is_some()) {
                        let named = base
                            .as_ref()
                            .and_then(|base| base.print.as_deref())
                            .filter(|_| !withheld);
                        crate::store::set_base_fingerprint(tx, &queued.id, named)?;
                    }
                    Some((
                        Generation {
                            apart: apart.clone(),
                            ..sending(&queued.id, base_version, None, &file.hash)
                        },
                        base.as_ref().and_then(|base| base.on),
                    ))
                }
                None => None,
            };
            let mut kept = Kept {
                writes: bound.writes.clone(),
                bytes: true,
                blob: blob.clone(),
                bases: Some({
                    let mut bases = recorded(Some(bound), sent);
                    // A permission changed since binding has been sent, so the item holds it from now on.
                    if file.executable != bases.executable {
                        bases.executable = None;
                    }
                    bases
                }),
                ..Kept::default()
            };
            // An edit of the name or the permission alone carries no bytes, so its answer settles none.
            if changed && let Some(queued) = queued {
                kept.writes.save += 1;
                kept.writes.queued.push(state::Queued {
                    id: queued.id.clone(),
                    save: kept.writes.save,
                    line: None,
                    default: false,
                });
            }
            Self::bind_in(tx, file, &held.id, Default::default(), Vec::new(), kept)
        };
        if changed {
            self.core.update_file_item_from(
                &held.id,
                &file.path,
                file.source
                    .as_deref()
                    .ok_or_else(|| CoreError::Io("file not captured".into()))?,
                &edit,
                AS_READ,
                |tx, queued| record(tx, Some(queued)),
            )?;
            return Ok(true);
        }
        if edit.properties.is_empty() {
            self.recording(|tx| record(tx, None))?;
            return Ok(false);
        }
        self.core.queueing(|tx| {
            let queued = crate::update_in(tx, &held.id, &edit, AS_READ, crate::Body::Folder)?;
            record(tx, Some(&queued))
        })?;
        Ok(true)
    }

    pub(super) fn bind_scanned(
        &self,
        file: &Scanned,
        item_id: &str,
        (links, embeds): (Vec<String>, Vec<String>),
        lines: Vec<state::Line>,
        kept: Kept,
    ) -> Result<()> {
        self.recording(|tx| Self::bind_in(tx, file, item_id, (links, embeds), lines, kept))
    }

    pub(super) fn recording(&self, record: impl FnOnce(&Connection) -> Result<()>) -> Result<()> {
        let conn = self.core.conn()?;
        let tx = conn.unchecked_transaction()?;
        record(&tx)?;
        tx.commit()?;
        Ok(())
    }

    pub(super) fn bind_in(
        conn: &Connection,
        file: &Scanned,
        item_id: &str,
        (links, embeds): (Vec<String>, Vec<String>),
        lines: Vec<state::Line>,
        kept: Kept,
    ) -> Result<()> {
        if let Some(tags) = kept.tags {
            let mut shown = super::shown::shown(conn, item_id)?.unwrap_or_default();
            match tags {
                Tags::Own(tags) => shown.tags = Some(tags),
                Tags::Original(tags) => shown.original_tags = Some(tags),
            }
            super::shown::keep(conn, item_id, &shown)?;
        }
        state::bind(
            conn,
            &state::Bound {
                path: file.key.clone(),
                item_id: item_id.to_string(),
                identity: file.recorded_mark(),
                volume: file.volume.clone(),
                content_hash: file.hash.clone(),
                presentation: (file.unreadable.is_none() && !kept.bytes).then(|| {
                    let mut presentation = file.document().presentation();
                    if let Some(body) = &kept.body {
                        presentation = presentation.with_body(body);
                    }
                    match kept.named {
                        Some((field, title)) => presentation.with(&field, title),
                        None => presentation,
                    }
                }),
                blob: kept.blob,
                written_hash: None,
                links,
                embeds,
                lines,
                edit_line: kept.edit_line,
                held: kept.held,
                writes: state::Writes {
                    misread: false,
                    ..kept.writes
                },
                bases: kept.bases.unwrap_or_else(super::bases::Bases::fresh),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::bases::Since;
    use super::*;

    fn held_at(occurred_at: &str) -> Item {
        Item {
            id: "item".into(),
            r#type: "core.note".into(),
            properties: Map::new(),
            state: ItemState::Active,
            tier: Some(crate::model::Tier::Library),
            version: 2,
            schema_version: 1,
            source: "test".into(),
            source_id: None,
            occurred_at: occurred_at.into(),
            created_at: "2026-09-01T10:00:00.000Z".into(),
            updated_at: "2026-09-01T10:00:00.000Z".into(),
            last_activity_at: "2026-09-01T10:00:00.000Z".into(),
            capture_latitude: None,
            capture_longitude: None,
            trashed_at: None,
            restored_at: None,
            read_only: false,
            read_only_reason: None,
            tags: Vec::new(),
        }
    }

    fn base(version: i64, print: &str) -> Base {
        Base {
            version,
            print: Some(print.into()),
            on: None,
        }
    }

    fn pulled(version: i64, print: &str, line: Option<i64>) -> Generation {
        Generation {
            read_back: true,
            ..Generation::written(version, Some(print.into()), line)
        }
    }

    fn standing(bases: &Bases, line: Option<i64>) -> Standing {
        let mut held = held_at("2026-10-06T00:00:00.000Z");
        held.version = 3;
        standing_of(bases, (line, false), &held, Some("f3"), false)
    }

    fn without_on(standing: Standing) -> Standing {
        match standing {
            Standing::Current(base) => Standing::Current(Base { on: None, ..base }),
            Standing::Behind(base) => Standing::Behind(Base { on: None, ..base }),
            Standing::Lineless(base) => Standing::Lineless(Base { on: None, ..base }),
            Standing::Apart(base) => Standing::Apart(Base { on: None, ..base }),
            other => other,
        }
    }

    #[test]
    fn a_line_on_the_copys_version_and_fingerprint_is_a_whole_replace() {
        let bases = Bases::of(pulled(3, "f3", Some(3)));
        assert_eq!(
            without_on(standing(&bases, Some(3))),
            Standing::Current(base(3, "f3"))
        );
    }

    #[test]
    fn a_line_on_an_older_generation_is_a_merge_on_it_with_its_fingerprint() {
        let mut bases = Bases::of(pulled(1, "f1", Some(1)));
        bases.add_written(pulled(3, "f3", Some(3)), Since::Content);
        assert_eq!(
            without_on(standing(&bases, Some(1))),
            Standing::Behind(base(1, "f1"))
        );
    }

    #[test]
    fn a_line_no_generation_holds_or_above_the_copy_is_unproven() {
        let bases = Bases::of(pulled(3, "f3", Some(3)));
        assert_eq!(standing(&bases, Some(99)), Standing::Unproven(None));
        let above = Bases::of(pulled(5, "f5", Some(5)));
        assert!(
            matches!(standing(&above, Some(5)), Standing::Unproven(Some(found)) if found.version == 5)
        );
    }

    #[test]
    fn a_generation_with_no_fingerprint_is_unproven_unless_the_server_gives_none() {
        let bases = Bases::of(Generation {
            read_back: true,
            ..Generation::written(3, None, Some(3))
        });
        assert!(matches!(
            standing(&bases, Some(3)),
            Standing::Unproven(Some(_))
        ));
        let mut held = held_at("2026-10-06T00:00:00.000Z");
        held.version = 3;
        assert!(matches!(
            standing_of(&bases, (Some(3), false), &held, Some("f3"), true),
            Standing::Current(_)
        ));
    }

    #[test]
    fn a_generation_whose_print_differs_at_the_held_version_is_unproven_though_the_server_gives_none()
     {
        let bases = Bases::of(pulled(3, "f3", Some(3)));
        let mut held = held_at("2026-10-06T00:00:00.000Z");
        held.version = 3;
        for withheld in [false, true] {
            assert!(matches!(
                standing_of(&bases, (Some(3), false), &held, Some("restored"), withheld),
                Standing::Unproven(Some(_))
            ));
            assert!(matches!(
                standing_of(&bases, (Some(3), false), &held, Some("f3"), withheld),
                Standing::Current(_)
            ));
        }
    }

    #[test]
    fn a_buffer_naming_the_original_is_read_against_the_files_own_sends_not_the_copys_versions() {
        let mut bases = Bases::fresh();
        bases.add_sent(sending("copy", 0, Some(2), "mine"), None);
        assert!(bases.answer("copy", 1, None, Default::default()));
        bases.add_written(pulled(2, "f2", Some(2)), Since::Content);
        let mut held = held_at("2026-10-06T00:00:00.000Z");
        held.version = 2;
        assert!(matches!(
            standing_of(&bases, (Some(2), false), &held, Some("f2"), false),
            Standing::Current(_)
        ));
        assert!(matches!(
            standing_of(&bases, (Some(2), true), &held, Some("f2"), false),
            Standing::Unproven(_)
        ));
    }

    #[test]
    fn a_line_on_an_unanswered_edit_waits_behind_it() {
        let mut bases = Bases::of(pulled(2, "f2", Some(2)));
        bases.add_sent(sending("edit", 2, Some(2), "bytes"), Some(1));
        assert_eq!(standing(&bases, Some(2)), Standing::Waiting);
    }

    #[test]
    fn a_dead_edits_line_is_a_base_only_where_the_copy_still_holds_it() {
        let mut bases = Bases::of(pulled(2, "f2", Some(2)));
        bases.add_sent(sending("edit", 2, Some(2), "bytes"), Some(1));
        bases.mark_dead("edit");
        assert!(matches!(
            standing(&bases, Some(2)),
            Standing::Unproven(Some(_))
        ));
        let mut current = Bases::of(pulled(3, "f3", Some(3)));
        current.add_sent(sending("edit", 3, Some(3), "bytes"), Some(1));
        current.mark_dead("edit");
        assert!(matches!(standing(&current, Some(3)), Standing::Current(_)));
    }

    #[test]
    fn a_consumed_line_is_based_on_the_answer_while_only_the_line_was_written_since() {
        let mut bases = Bases::of(pulled(2, "f2", Some(2)));
        bases.add_sent(sending("edit", 2, Some(2), "bytes"), Some(1));
        assert!(bases.answer("edit", 3, Some("f3".into()), Default::default()));
        assert_eq!(
            without_on(standing(&bases, Some(2))),
            Standing::Current(base(3, "f3"))
        );
        bases.add_written(pulled(3, "f3", Some(3)), Since::Line);
        assert_eq!(
            without_on(standing(&bases, Some(2))),
            Standing::Current(base(3, "f3"))
        );
        bases.add_written(pulled(4, "f4", Some(3)), Since::Content);
        assert!(matches!(standing(&bases, Some(2)), Standing::Unproven(_)));
    }

    #[test]
    fn an_answer_the_file_does_not_show_in_full_is_apart_until_a_pull_writes_the_file() {
        let apart = super::super::bases::Apart {
            version: 1,
            fingerprint: Some("f1".into()),
            held: None,
            owed: false,
            copy: None,
        };
        let mut bases = Bases::of(pulled(1, "f1", Some(1)));
        bases.add_sent(sending("edit", 1, Some(1), "bytes"), Some(1));
        assert!(bases.answer(
            "edit",
            3,
            Some("f3".into()),
            [("body".to_string(), apart)].into()
        ));
        for line in [Some(1), None] {
            assert_eq!(
                without_on(standing(&bases, line)),
                Standing::Apart(base(3, "f3")),
                "{line:?}"
            );
        }
        bases.add_written(pulled(3, "f3", Some(3)), Since::Content);
        assert_eq!(
            without_on(standing(&bases, Some(3))),
            Standing::Current(base(3, "f3"))
        );
    }

    #[test]
    fn a_line_less_file_is_a_merge_on_its_last_generation_once_read_back() {
        let mut bases = Bases::of(Generation {
            read_back: false,
            ..Generation::written(2, Some("f2".into()), None)
        });
        assert_eq!(standing(&bases, None), Standing::Unproven(None));
        bases.add_written(pulled(3, "f3", None), Since::Content);
        assert_eq!(
            without_on(standing(&bases, None)),
            Standing::Lineless(base(3, "f3")),
            "never a whole replace, even on the copy's version"
        );
    }

    #[test]
    fn a_line_less_file_waits_on_its_create() {
        let mut bases = Bases::fresh();
        bases.add_sent(sending("create", 0, None, "bytes"), None);
        assert_eq!(standing(&bases, None), Standing::Waiting);
    }

    fn naming(time: Option<&str>) -> fields::Lines {
        fields::Lines {
            occurred_at: time.map(str::to_string),
            ..fields::Lines::default()
        }
    }

    #[test]
    fn a_current_files_time_is_sent_only_where_it_differs_from_the_items() {
        let held = held_at("2026-10-06T00:00:00.000Z");
        let current = Standing::Current(base(2, "f2"));
        let record = shown::TagRecord::first(None, 2, fields::Own::of(&held));
        let moved = own_changes(
            &naming(Some("2026-10-07T00:00:00.000Z")),
            &current,
            &held,
            Some(&record),
            Some(2),
            (&BTreeSet::new(), false),
            None,
        );
        assert_eq!(
            moved.changes.occurred_at.as_deref(),
            Some("2026-10-07T00:00:00.000Z")
        );
        for same in [Some("2026-10-06T00:00:00.000Z"), None] {
            let quiet = own_changes(
                &naming(same),
                &current,
                &held,
                Some(&record),
                Some(2),
                (&BTreeSet::new(), false),
                None,
            );
            assert!(quiet.changes.is_empty(), "{same:?} was sent as a change");
            assert_eq!(quiet.flag, None);
        }
    }

    #[test]
    fn a_consumed_lines_own_fields_are_flagged_and_never_sent() {
        let held = held_at("2026-10-06T00:00:00.000Z");
        let consumed = own_changes(
            &naming(Some("2026-10-01T00:00:00.000Z")),
            &Standing::Current(base(2, "f2")),
            &held,
            None,
            Some(1),
            (&BTreeSet::new(), false),
            None,
        );
        assert!(consumed.changes.is_empty());
        assert!(
            consumed
                .flag
                .is_some_and(|reason| reason.contains("occurred_at")),
            "the line was not named"
        );
    }

    #[test]
    fn a_files_time_behind_the_item_is_flagged_and_never_sent() {
        let held = held_at("2026-10-06T00:00:00.000Z");
        let behind = own_changes(
            &naming(Some("2026-10-01T00:00:00.000Z")),
            &Standing::Behind(base(1, "f1")),
            &held,
            None,
            Some(1),
            (&BTreeSet::new(), false),
            None,
        );
        assert!(behind.changes.is_empty());
        assert!(
            behind
                .flag
                .is_some_and(|reason| reason.contains("occurred_at")),
            "the line was not named"
        );
    }

    fn tagged(tags: &[&str]) -> fields::Lines {
        fields::Lines {
            tags: Some(tags.iter().map(|tag| tag.to_string()).collect()),
            ..fields::Lines::default()
        }
    }

    // folder-files/unproven-copy-lines-taken-out: a tag a pull took out of the copy's own file is refused at any line.
    #[test]
    fn a_buffer_naming_a_copys_original_adds_no_tag_a_pull_took_out_of_the_copys_file() {
        let held = held_at("2026-10-06T00:00:00.000Z");
        let current = Standing::Current(base(2, "f2"));
        let record = shown::TagRecord::first(None, 2, fields::Own::of(&held));
        let taken = BTreeSet::from(["kept".to_string()]);
        let refused = own_changes(
            &tagged(&["kept"]),
            &current,
            &held,
            Some(&record),
            Some(2),
            (&taken, false),
            None,
        );
        assert!(refused.changes.added.is_empty());
        assert!(
            refused
                .flag
                .is_some_and(|reason| reason.contains("the tag “kept”")),
            "the tag was not named"
        );
        // The witness: with nothing taken out of the copy's file, the same buffer adds the tag.
        let added = own_changes(
            &tagged(&["kept"]),
            &current,
            &held,
            Some(&record),
            Some(2),
            (&BTreeSet::new(), false),
            None,
        );
        assert_eq!(added.changes.added, vec!["kept".to_string()]);
    }

    // A save's own tag that the server refused stays among the record's moves; the tag is not on the item.
    #[test]
    fn a_refused_tag_a_save_left_among_the_moves_holds_back_no_later_save() {
        let held = held_at("2026-10-06T00:00:00.000Z");
        let current = Standing::Current(base(2, "f2"));
        let record = shown::TagRecord::first(None, 2, fields::Own::of(&held));
        let added = own_changes(
            &tagged(&["refused"]),
            &current,
            &held,
            Some(&record),
            Some(2),
            (&BTreeSet::new(), false),
            None,
        );
        assert_eq!(added.changes.added, vec!["refused".to_string()]);
        let saved = added.base.expect("the save changed what the file agrees");
        assert!(
            saved
                .at(Some(2))
                .is_some_and(|moved| moved.added.contains("refused"))
        );
        let mended = own_changes(
            &tagged(&["good"]),
            &current,
            &held,
            Some(&saved),
            Some(2),
            (&BTreeSet::new(), false),
            None,
        );
        assert_eq!(mended.changes.added, vec!["good".to_string()]);
        assert!(mended.changes.removed.is_empty());
        assert_eq!(mended.flag, None, "a tag the item never held was held back");
        // The witness: had the server taken the tag, a buffer at the line that lacks it is held back.
        let mut taken = held.clone();
        taken.tags = vec!["refused".to_string()];
        let behind = own_changes(
            &tagged(&[]),
            &current,
            &taken,
            Some(&saved),
            Some(2),
            (&BTreeSet::new(), false),
            None,
        );
        assert!(behind.changes.removed.is_empty());
        assert!(
            behind
                .flag
                .is_some_and(|reason| reason.contains("the tag “refused”"))
        );
    }

    fn tagged_item(tags: &[&str]) -> Item {
        let mut held = held_at("2026-10-06T00:00:00.000Z");
        held.tags = tags.iter().map(|tag| tag.to_string()).collect();
        held
    }

    // folder-documents/behind-tags: a second save while the first is unanswered, at the item's exact line.
    #[test]
    fn a_waiting_save_at_the_items_line_names_each_tag_and_the_way_out_its_line_allows() {
        let held = tagged_item(&["a"]);
        let unproven = shown::TagRecord::first(Some(2), 2, fields::Own::of(&held));
        let waiting = own_changes(
            &tagged(&["b"]),
            &Standing::Waiting,
            &held,
            Some(&unproven),
            Some(2),
            (&BTreeSet::new(), false),
            None,
        );
        assert!(waiting.changes.is_empty());
        assert_eq!(
            waiting.flag.as_deref(),
            Some(
                "Marfa didn't add the tag “b” or remove the tag “a”, because it doesn't have a full record of this version of the file, so it can't tell the file apart from an older copy of it. Make the changes in Marfa, or edit the file's text, save, and make them again once the file updates."
            )
        );
        let older = own_changes(
            &tagged(&["b"]),
            &Standing::Waiting,
            &held,
            Some(&unproven),
            Some(1),
            (&BTreeSet::new(), false),
            None,
        );
        assert!(older.flag.is_some_and(|flag| {
            flag.contains("this file is older than the item in Marfa. Make the changes in Marfa.")
        }),);
    }

    // folder-sync/conflict-use-file: a tier asked for again goes out at a line no record proves, and a tag still does not leave.
    #[test]
    fn a_tier_asked_for_again_is_sent_at_a_line_unproven() {
        let conn = crate::store::open_in_memory().unwrap();
        let held = tagged_item(&["theirs"]);
        let saved = fields::Lines {
            tier: Some(crate::model::Tier::Feed),
            ..tagged(&[])
        };
        let send = |record: Option<shown::TagRecord>| {
            own_changes(
                &saved,
                &Standing::Apart(base(1, "f1")),
                &held,
                record.as_ref(),
                Some(1),
                (&BTreeSet::new(), false),
                None,
            )
            .changes
        };
        assert!(send(None).is_empty());
        shown::ask_again(&conn, &held, Some(1), |field| field == "tier").unwrap();
        let sent = send(shown::shown(&conn, &held.id).unwrap().unwrap().tags);
        assert_eq!(sent.tier, Some(crate::model::Tier::Feed));
        assert!(
            sent.removed.is_empty(),
            "the other writer's tag was removed"
        );
    }

    // folder-files/unproven-copy-tags-kept: a buffer naming a copy's original only adds, even at a line the copy's snapshot proves.
    #[test]
    fn a_buffer_naming_a_copys_original_removes_no_tag_and_moves_no_state() {
        let held = tagged_item(&["a"]);
        let proven = shown::TagRecord::first(None, 2, fields::Own::of(&held));
        assert!(proven.at(Some(2)).is_some());
        let archived = fields::Lines {
            state: Some(ItemState::Archived),
            ..tagged(&["b"])
        };
        let named = |names_original| {
            own_changes(
                &archived,
                &Standing::Current(base(2, "f2")),
                &held,
                Some(&proven),
                Some(2),
                (&BTreeSet::new(), names_original),
                None,
            )
        };
        let original = named(true);
        assert_eq!(original.changes.added, vec!["b".to_string()]);
        assert!(original.changes.removed.is_empty());
        assert_eq!(original.changes.state, None);
        assert_eq!(
            original.flag.as_deref(),
            Some(
                "Marfa didn't remove the tag “a” or change the state to archived, because this file became a conflicted copy and still names the original item. Make the changes in Marfa."
            )
        );
        // The witness: a buffer naming the copy itself at the same proven line removes the tag and archives.
        let own = named(false);
        assert_eq!(own.changes.removed, vec!["a".to_string()]);
        assert_eq!(own.changes.state, Some(ItemState::Archived));
        assert_eq!(own.flag, None);
    }
}
