use std::collections::{BTreeMap, BTreeSet};

use marfa_rules::conflict::{MergePolicy, Strategy};
use marfa_rules::number::same_value;
use rusqlite::Connection;

use super::bases::{Apart, Bases, InCopy, print_at};
use super::edge_types::EdgeTypes;
use super::state::Field;
use super::{
    Catalog, Item, Map, Path, Result, Scanned, Value, bytes_of, carries_frontmatter, document,
    fields, name_of, names, state, title_of,
};
use crate::model::{BlockedReason, QueuedWrite, WriteKind};

const BYTES_FIELD: &str = "blob_ref";

// The version a create makes. The queue names it 0 until the create's answer moves the edits based on it (`queue-and-verdicts/as-read-own-create`).
const MADE: i64 = 1;

fn same(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => same_value(a, b),
        (None, None) => true,
        _ => false,
    }
}

fn print_of(value: Option<&Value>) -> String {
    state::hash(
        present(value)
            .unwrap_or(&Value::Null)
            .to_string()
            .as_bytes(),
    )
}

fn shown_by(
    presentation: &document::Presentation,
    path: &str,
    r#type: &str,
    (catalog, edge_types): (&Catalog, &EdgeTypes),
) -> Map<String, Value> {
    let mut shown = if carries_frontmatter(Path::new(path)) {
        fields::read(presentation.front(), edge_types)
            .unwrap_or_default()
            .properties
    } else {
        Map::new()
    };
    shown.insert(
        fields::body_field(catalog, r#type).into(),
        Value::String(presentation.body().into()),
    );
    shown
}

// The properties the document last recorded of `bound` shows: a title line a rename left as it was shows nothing.
fn shown_of(
    bound: &state::Bound,
    r#type: &str,
    types: (&Catalog, &EdgeTypes),
) -> Option<Map<String, Value>> {
    let presentation = bound.presentation.as_ref()?;
    let mut shown = shown_by(presentation, &bound.path, r#type, types);
    if let Some(renamed) = &bound.writes.deferred_title
        && shown.get(&renamed.field) == Some(&renamed.shown)
    {
        shown.remove(&renamed.field);
    }
    Some(shown)
}

fn of_bytes(blob: &str) -> Map<String, Value> {
    Map::from_iter([(BYTES_FIELD.to_string(), Value::String(blob.into()))])
}

struct Waiting {
    // The server answered it and settled nothing, so a later save does not follow it.
    stuck: bool,
    version: i64,
    print: Option<String>,
    changes: Map<String, Value>,
    clears: Vec<String>,
    read: Map<String, Value>,
    // Whether `changes` names no property the edit sends as an older version held it.
    known: bool,
}

impl Waiting {
    fn of(conn: &Connection, row: &QueuedWrite) -> Result<Waiting> {
        let read = match crate::store::read_of(conn, &row.id)? {
            Some(read) => serde_json::from_str::<Value>(&read)?["properties"]
                .as_object()
                .cloned()
                .unwrap_or_default(),
            None => Map::new(),
        };
        let (changes, clears) = crate::store::open_changes(conn, row, &read)?;
        Ok(Waiting {
            stuck: match row.verdict {
                None => false,
                _ => row.blocked_reason() != Some(BlockedReason::CredentialRefused),
            },
            version: row.base_version.filter(|base| *base != 0).unwrap_or(MADE),
            print: crate::store::base_fingerprint(conn, &row.id)?,
            changes,
            clears,
            known: row.kind == WriteKind::CreateItem || !read.is_empty(),
            read,
        })
    }

    fn sets(&self, field: &str) -> bool {
        self.changes.contains_key(field)
    }

    fn carries(&self, field: &str) -> bool {
        self.sets(field) || self.clears.iter().any(|cleared| cleared == field)
    }
}

// A version of the item and its fingerprint.
pub(super) type At = (i64, Option<String>);

fn as_queued(base: At, unheard: bool) -> At {
    match base {
        (MADE, _) if unheard => (0, None),
        base => base,
    }
}

// What tells which version a save of a field is based on: the newest whose value of it the file showed.
pub(super) struct Ground {
    // The server's item, beneath whatever waits.
    item: Item,
    print: Option<String>,
    waiting: Vec<Waiting>,
    // The create whose answer has not come, where the server's item shows that it landed.
    unheard: Option<Waiting>,
    apart: BTreeMap<String, Apart>,
    // What the file was last known as, whatever waits.
    known: Option<At>,
    title: String,
    name: String,
    policy: Option<MergePolicy>,
}

impl Ground {
    pub(super) fn of(
        conn: &Connection,
        item: &Item,
        (path, bases): (&str, &Bases),
        catalog: &Catalog,
    ) -> Result<Ground> {
        let beneath = server_item(conn, &item.id)?.unwrap_or_else(|| item.clone());
        let mut waiting = Vec::new();
        let mut unheard = None;
        for row in crate::store::waiting_writes_for_item(conn, &item.id)? {
            let own_create =
                row.kind == WriteKind::CreateItem && row.base_version.unwrap_or(0) == 0;
            if own_create && beneath.version > 0 {
                unheard = Some(Waiting::of(conn, &row)?);
            } else if row.writes_item() {
                waiting.push(Waiting::of(conn, &row)?);
            }
        }
        Ok(Ground {
            print: print_at(conn, &item.id, beneath.version)?,
            waiting,
            apart: in_live_copies(
                conn,
                bases
                    .latest()
                    .map(|latest| latest.apart.clone())
                    .unwrap_or_default(),
            )?,
            known: bases
                .last_known()
                .map(|known| (known.version, known.fingerprint.clone()))
                .or_else(|| unheard.is_some().then_some((MADE, None))),
            unheard,
            title: fields::title_field(catalog, &beneath.r#type).into(),
            name: name_of(path).into(),
            policy: crate::catalog::merge_policy(conn, &beneath.r#type)?,
            item: beneath,
        })
    }

    fn held(&self, field: &str) -> Option<&Value> {
        self.item.properties.get(field)
    }

    // Whether the field is the title of `item`, and the file shows it by its name alone.
    fn names_title(&self, field: &str, shown: Option<&Value>, item: &Item) -> bool {
        field == self.title
            && shown.is_none()
            && item
                .properties
                .get(field)
                .and_then(Value::as_str)
                .is_some_and(|title| names::in_step(&self.name, title))
    }

    fn shows(&self, field: &str, shown: Option<&Value>) -> bool {
        same(present(shown), present(self.held(field)))
            || self.names_title(field, shown, &self.item)
    }

    fn carrying(&self, field: &str) -> Option<&Waiting> {
        self.waiting.iter().rev().find(|edit| edit.carries(field))
    }

    // The version `edit` was made from, unless the item still holds the value of the field that `edit` read.
    fn beneath(&self, edit: &Waiting, field: &str) -> Option<At> {
        let stands = !edit.read.is_empty() && same(present(edit.read.get(field)), self.held(field));
        (!stands).then(|| (edit.version, edit.print.clone()))
    }

    // Whether a later save carries the edit's change again: the server can still refuse the edit, or is never sent it as it stands.
    fn repeats(&self, edit: &Waiting, field: &str) -> bool {
        edit.known && (!edit.stuck || self.beneath(edit, field).is_none())
    }

    // Whether a change of the field is judged alike on every version from the one it is based on: the item holds the value it held then, or the type gives the later writer's. A change a refused edit carried stays on the version that edit named (`folder-documents/version-rewrite-refused`).
    fn stands(&self, field: &str) -> bool {
        let apart = self.apart.get(field);
        !apart.is_some_and(|apart| apart.owed)
            && (self
                .policy
                .as_ref()
                .is_some_and(|policy| policy.strategy_for(field) == Strategy::LastWriterWins)
                || apart
                    .and_then(|apart| apart.held.as_ref())
                    .is_some_and(|held| *held == print_of(self.held(field))))
    }

    // The version a change of the field from `shown` is based on, where it is not the one the copy holds.
    pub(super) fn base(&self, field: &str, shown: Option<&Value>) -> Option<At> {
        let carrying = self.carrying(field);
        if carrying.is_some_and(|edit| !edit.stuck) || self.shows(field, shown) {
            return None;
        }
        let found = match (carrying, self.apart.get(field)) {
            (Some(edit), _) => self.beneath(edit, field),
            _ if self.stands(field) => None,
            (None, Some(apart)) => Some((apart.version, apart.fingerprint.clone())),
            (None, None) => self.known.clone(),
        };
        found.filter(|(version, _)| (1..self.item.version).contains(version))
    }

    // The conflicted copy a change of the field is an edit of, where one holds what the file showed.
    fn copy(&self, field: &str, base: Option<&At>) -> Option<InCopy> {
        base?;
        match self.carrying(field) {
            Some(_) => None,
            None => self.apart.get(field)?.copy.clone(),
        }
    }

    fn apart(&self, field: &str, at: Option<At>, owed: bool) -> Apart {
        let held = at.is_none().then(|| print_of(self.held(field)));
        let (version, fingerprint) = at.unwrap_or_else(|| (self.item.version, self.print.clone()));
        Apart {
            version,
            fingerprint,
            held,
            owed,
            copy: None,
        }
    }

    // The fields a pull writes as a waiting edit asks for them, where the server's item holds them otherwise.
    fn laid_over(&self, shown: &Map<String, Value>) -> BTreeMap<String, Apart> {
        let mut apart = BTreeMap::new();
        let waiting = self.waiting.iter().filter(|edit| edit.version > 0);
        for edit in self.unheard.iter().chain(waiting) {
            for field in edit.changes.keys().chain(&edit.clears) {
                if !self.shows(field, shown.get(field)) {
                    let at = self.beneath(edit, field);
                    apart.insert(field.clone(), self.apart(field, at, false));
                }
            }
        }
        apart
    }
}

// Lets go of each copy this device doesn't hold outside the bin.
fn in_live_copies(
    conn: &Connection,
    mut fields: BTreeMap<String, Apart>,
) -> Result<BTreeMap<String, Apart>> {
    for apart in fields.values_mut() {
        if let Some(copy) = &apart.copy
            && crate::store::item_by_id(conn, &copy.item)?
                .is_none_or(|item| item.state == crate::model::ItemState::Trashed)
        {
            apart.copy = None;
        }
    }
    Ok(fields)
}

// A recorded read names a property the item did not hold as null.
fn present(value: Option<&Value>) -> Option<&Value> {
    value.filter(|value| !value.is_null())
}

#[derive(Default)]
struct Part {
    // None for the version the copy holds.
    base: Option<At>,
    // The conflicted copy the edit goes to in place of the item.
    copy: Option<InCopy>,
    // The older version of the unanswered edit it follows, which the server can judge it on too.
    behind: Option<At>,
    properties: Map<String, Value>,
    clears: Vec<String>,
    // What each field is changed from, null where that is nothing or unknown.
    read: Map<String, Value>,
}

pub(super) struct Changed {
    // The one on the version the copy holds first.
    parts: Vec<Part>,
    // Whether the file shows a field otherwise than the version the save would name holds it, so only `parts` may be sent.
    pub(super) apart: bool,
    // What the file still shows apart from the item beside `parts`.
    pub(super) left: BTreeMap<String, Apart>,
    current: At,
    unheard: bool,
}

impl Changed {
    fn fields<'a>(&'a self, part: &'a Part) -> impl Iterator<Item = (String, Apart)> + 'a {
        let (version, fingerprint) = part
            .base
            .as_ref()
            .or(part.behind.as_ref())
            .unwrap_or(&self.current)
            .clone();
        let apart = Apart {
            version,
            fingerprint,
            held: None,
            owed: false,
            copy: part.copy.clone(),
        };
        part.properties
            .keys()
            .chain(&part.clears)
            .map(move |field| (field.clone(), apart.clone()))
    }

    // What the file shows apart from the item beside what the part at `at` sends.
    fn beside(&self, at: usize) -> BTreeMap<String, Apart> {
        let mut left = self.left.clone();
        for (_, part) in self.parts.iter().enumerate().filter(|(n, _)| *n != at) {
            left.extend(self.fields(part));
        }
        left
    }

    pub(super) fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    // The edits to queue, those of the item first: at least one of the item where the save changes more of it than properties. The last `alone` are empty.
    pub(super) fn edits(
        mut self,
        held: &Item,
        print: Option<&str>,
        (beside, alone): (bool, usize),
    ) -> Vec<Edited> {
        let current = || (held.version, print.map(str::to_string));
        if beside && self.parts.first().is_none_or(|part| part.copy.is_some()) {
            self.parts.insert(0, Part::default());
        }
        self.parts
            .extend(std::iter::repeat_with(Part::default).take(alone));
        let apart: Vec<_> = (0..self.parts.len())
            .map(|at| match &self.parts[at] {
                part if part.copy.is_some() => self.fields(part).collect(),
                _ => self.beside(at),
            })
            .collect();
        self.parts
            .into_iter()
            .zip(apart)
            .map(|(part, apart)| Edited {
                read: Some(part.read),
                base: match &part.copy {
                    Some(copy) => (copy.version, copy.fingerprint.clone()),
                    None => part
                        .base
                        .map_or_else(current, |base| as_queued(base, self.unheard)),
                },
                copy: part.copy,
                properties: part.properties,
                clears: part.clears,
                apart,
            })
            .collect()
    }

    pub(super) fn owed(&self) -> BTreeMap<String, Apart> {
        let owed = |(field, apart)| {
            (
                field,
                Apart {
                    owed: true,
                    ..apart
                },
            )
        };
        self.parts
            .iter()
            .flat_map(|part| self.fields(part))
            .map(owed)
            .collect()
    }
}

pub(super) struct Edited {
    pub(super) base: At,
    // The conflicted copy the edit is of, in place of the item.
    pub(super) copy: Option<InCopy>,
    pub(super) properties: Map<String, Value>,
    pub(super) clears: Vec<String>,
    // What each field is changed from. None where that is what the copy holds.
    pub(super) read: Option<Map<String, Value>>,
    pub(super) apart: BTreeMap<String, Apart>,
}

impl Edited {
    pub(super) fn on(base: At, properties: Map<String, Value>) -> Edited {
        Edited {
            base,
            copy: None,
            properties,
            clears: Vec::new(),
            read: None,
            apart: BTreeMap::new(),
        }
    }
}

pub(super) struct Save<'a> {
    pub(super) bound: &'a state::Bound,
    // The file's path now, which a rename changes.
    pub(super) path: &'a str,
    // The copy's item, with every waiting write laid over.
    pub(super) item: &'a Item,
    pub(super) now: &'a Map<String, Value>,
    pub(super) line: Option<i64>,
    // The title property, where the file's new name changes it.
    pub(super) retitled: Option<&'a str>,
}

// folder-documents/version-merged-diff: what a save changes of what the file last showed. None where no text of the file is recorded.
pub(super) fn changed(
    conn: &Connection,
    save: &Save<'_>,
    (catalog, edge_types): (&Catalog, &EdgeTypes),
) -> Result<Option<Changed>> {
    let Save {
        bound,
        path,
        item,
        now,
        line,
        retitled,
    } = save;
    let Some(shown) = shown_of(bound, &item.r#type, (catalog, edge_types)) else {
        return Ok(None);
    };
    let ground = Ground::of(conn, item, (&bound.path, &bound.bases), catalog)?;
    let mut names: BTreeSet<&String> = now.keys().chain(shown.keys()).collect();
    if carries_frontmatter(Path::new(&bound.path)) {
        names.extend(ground.item.properties.keys());
        names.extend(ground.waiting.iter().flat_map(|edit| &edit.clears));
        names.extend(ground.apart.keys());
    }
    let mut parts: Vec<Part> = Vec::new();
    let mut left = ground.apart.clone();
    let mut apart = !left.is_empty();
    let waits = bound.bases.waiting();
    apart |= waits && (ground.unheard.is_some() || ground.waiting.iter().any(|edit| edit.stuck));
    let mut untouched = Vec::new();
    for field in names {
        let (was, is) = (shown.get(field), now.get(field));
        // A file that shows no title line shows its title by its name.
        let by_name = (*field == ground.title && was.is_none() && is.is_none())
            .then(|| Value::String(title_of(path)));
        let held = ground.held(field);
        if is.is_none()
            && let Some(value) = was.or(held)
            && !fields::carried(field, value, edge_types)?
        {
            continue;
        }
        apart |= waits
            && (was.is_some() || *line == Some(item.version))
            && !same(present(was), present(item.properties.get(field)))
            && !ground.names_title(field, was, item);
        // folder-documents/version-absent-merge: a file with no version line removes nothing.
        let owed = ground.apart.get(field).is_some_and(|apart| apart.owed);
        let changes = !same(was, is) && (is.is_some() || line.is_some())
            || *retitled == Some(field.as_str())
            || owed;
        let carrying = ground.carrying(field);
        let asks = is.or(by_name.as_ref());
        let mut read = match carrying {
            // An edit the server can still take lands before this one.
            Some(edit) if !edit.stuck => edit.changes.get(field),
            // The edit that carried an owed value was refused, so no version is known to hold it as read.
            _ => was.filter(|_| !(owed && same(was, is))),
        };
        let base = if changes && same(present(asks), present(held)) {
            left.remove(field);
            if carrying.is_none() {
                continue;
            }
            None
        } else if changes {
            ground.base(field, was)
        } else if let Some(edit) = carrying
            && edit.sets(field) == asks.is_some()
            && ground.repeats(edit, field)
        {
            if edit.stuck {
                read = edit.read.get(field);
            }
            None
        } else {
            untouched.push(field);
            continue;
        };
        left.remove(field);
        let copy = ground.copy(field, base.as_ref());
        let behind = carrying
            .filter(|edit| base.is_none() && !edit.stuck && edit.version < ground.item.version)
            .map(|edit| (edit.version, edit.print.clone()));
        let part = match parts
            .iter_mut()
            .find(|part| part.base == base && part.copy == copy && part.behind == behind)
        {
            Some(part) => part,
            None => parts.push_mut(Part {
                base,
                copy,
                behind,
                properties: Map::new(),
                clears: Vec::new(),
                read: Map::new(),
            }),
        };
        part.read
            .insert(field.clone(), read.cloned().unwrap_or(Value::Null));
        match asks {
            Some(value) => {
                part.properties.insert(field.clone(), value.clone());
            }
            None => part.clears.push(field.clone()),
        }
    }
    parts.sort_by_key(|part| {
        let version = part.base.as_ref().map(|(version, _)| *version);
        (part.copy.is_some(), version)
    });
    let older = parts
        .iter()
        .any(|part| part.base.is_some() && part.copy.is_none());
    for field in untouched {
        let shows = ground.shows(field, shown.get(field));
        if !left.contains_key(field) && (older || !shows) {
            let at = ground.base(field, shown.get(field));
            left.insert(field.clone(), ground.apart(field, at, false));
        }
    }
    Ok(Some(Changed {
        parts,
        apart,
        left,
        current: (ground.item.version, ground.print.clone()),
        unheard: ground.unheard.is_some(),
    }))
}

// The fields a pull writes into the file otherwise than the server's item holds them, for an edit that waits.
pub(super) fn laid_over(
    conn: &Connection,
    item: &Item,
    (path, bases, written): (&str, &Bases, Option<&document::Presentation>),
    (catalog, edge_types): (&Catalog, &EdgeTypes),
) -> Result<BTreeMap<String, Apart>> {
    if !crate::store::item_waits(conn, &item.id)? {
        return Ok(BTreeMap::new());
    }
    let shown = match (written, bytes_of(item, catalog)) {
        (Some(written), _) => shown_by(written, path, &item.r#type, (catalog, edge_types)),
        (None, Some(blob)) => of_bytes(blob),
        (None, None) => return Ok(BTreeMap::new()),
    };
    Ok(Ground::of(conn, item, (path, bases), catalog)?.laid_over(&shown))
}

pub(super) fn server_item(conn: &Connection, id: &str) -> Result<Option<Item>> {
    Ok(match crate::store::beneath_item(conn, id)? {
        Some(item) => Some(item),
        None => crate::store::item_by_id(conn, id)?,
    })
}

// What the file of `bound` shows, as the properties of an item of `r#type`: a file item's bytes stand for it.
fn shown_in(
    bound: &state::Bound,
    r#type: &str,
    types: (&Catalog, &EdgeTypes),
) -> Option<Map<String, Value>> {
    if let Some(blob) = &bound.blob {
        return Some(of_bytes(blob));
    }
    shown_of(bound, r#type, types)
}

pub(super) struct Answer<'a> {
    pub(super) write: &'a str,
    pub(super) sent: &'a Value,
    pub(super) base: Option<At>,
    pub(super) at: At,
    pub(super) item: Option<&'a Item>,
    // The server kept an earlier edit from the same file over this one.
    pub(super) conflicts_with_own: bool,
    // The conflicted copy the server wrote, and the fields it holds as the edit sent them.
    pub(super) copy: Option<(String, BTreeSet<String>)>,
}

// folder-documents/version-field-base: what the file shows otherwise than the answer left the item.
pub(super) fn answered(
    conn: &Connection,
    bound: &state::Bound,
    answer: &Answer<'_>,
    types: (&Catalog, &EdgeTypes),
) -> Result<BTreeMap<String, Apart>> {
    let (catalog, edge_types) = types;
    let r#type = match answer.item {
        Some(item) => item.r#type.clone(),
        None => match crate::store::item_by_id(conn, &bound.item_id)? {
            Some(item) => item.r#type,
            None => return Ok(BTreeMap::new()),
        },
    };
    let Some(shown) = shown_in(bound, &r#type, types) else {
        return Ok(BTreeMap::new());
    };
    let sent = bound
        .bases
        .held
        .iter()
        .find(|generation| generation.write() == Some(answer.write));
    // Another edit answered since this one was queued says more of the fields this one doesn't name.
    let since = bound
        .bases
        .last_known()
        .filter(|known| sent.is_some_and(|sent| known.seq > sent.seq));
    let title = fields::title_field(catalog, &r#type);
    let empty = Map::new();
    let held = answer.item.map_or(&empty, |item| &item.properties);
    let mut names: BTreeSet<&String> = shown.keys().collect();
    if bound.blob.is_none() && carries_frontmatter(Path::new(&bound.path)) {
        names.extend(held.keys());
    }
    let changed = named_by(answer.sent);
    let owed = bound.bases.owed();
    let mut apart = BTreeMap::new();
    for field in names {
        let value = held.get(field);
        let named = field == title
            && !shown.contains_key(field)
            && value
                .and_then(Value::as_str)
                .is_some_and(|title| names::in_step(name_of(&bound.path), title));
        if answer.item.is_some() && (same(present(shown.get(field)), present(value)) || named)
            || !shown.contains_key(field)
                && match value {
                    Some(value) => !fields::carried(field, value, edge_types)?,
                    None => true,
                }
        {
            continue;
        }
        let carried = changed.contains(field);
        let own = answer.conflicts_with_own && carried;
        let at = |at: Option<At>| {
            let held = at.is_none().then(|| print_of(value));
            let (version, fingerprint) = at.unwrap_or_else(|| answer.at.clone());
            Apart {
                version,
                fingerprint,
                held: held.filter(|_| answer.item.is_some()),
                owed: own,
                copy: None,
            }
        };
        let before = sent.and_then(|sent| sent.apart.get(field));
        let sent_value = answer.sent["properties"].get(field);
        // The device refused a save after this edit that changed the field again.
        let later = owed
            .get(field)
            .filter(|_| !carried || !same(present(sent_value), present(shown.get(field))));
        let shows = match (later, before, since) {
            _ if own => at(None),
            _ if carried => Apart {
                copy: match &answer.copy {
                    Some((copy, holds)) if holds.contains(field) => {
                        Some(InCopy::at(copy.clone(), 1, None))
                    }
                    _ => None,
                },
                ..at(answer.base.clone())
            },
            (Some(later), ..) => later.clone(),
            (_, _, Some(known)) => match known.apart.get(field) {
                Some(apart) => apart.clone(),
                None => at(Some((known.version, known.fingerprint.clone()))),
            },
            (_, Some(before), None) => before.clone(),
            (_, None, None) => at(answer.base.clone()),
        };
        // The item holds the value it held at the version `shows` names, so the change would be judged alike on this one.
        let stands = match carried {
            true => same(sent_value, value),
            false => {
                shows
                    .held
                    .as_ref()
                    .is_some_and(|held| *held == print_of(value))
                    || answer
                        .base
                        .as_ref()
                        .is_some_and(|(base, _)| *base == shows.version && base + 1 == answer.at.0)
            }
        };
        let moves =
            answer.item.is_some() && stands && (carried || later.is_none()) && shows.copy.is_none();
        let mut shows = if moves { at(None) } else { shows };
        shows.owed |= later.is_some();
        apart.insert(field.clone(), shows);
    }
    Ok(apart)
}

pub(super) fn named_by(body: &Value) -> BTreeSet<String> {
    let set = body.get("properties").and_then(Value::as_object);
    set.into_iter()
        .flat_map(Map::keys)
        .cloned()
        .chain(crate::store::cleared(body).map(str::to_string))
        .collect()
}

// The fields an edit changes. What it changed them from is what it recorded, or else what `held_at` says the item held at its version.
pub(super) fn asked(
    conn: &Connection,
    row: &QueuedWrite,
    held_at: &BTreeMap<i64, Map<String, Value>>,
) -> Result<Vec<String>> {
    let edit = Waiting::of(conn, row)?;
    let held = held_at.get(&edit.version).filter(|_| !edit.known);
    let own = |field: &&String| {
        held.is_none_or(|held| !same(present(held.get(*field)), present(edit.changes.get(*field))))
    };
    let fields = edit.changes.keys().chain(&edit.clears);
    Ok(fields.filter(own).cloned().collect())
}

// What a refused edit changed, for the next save to carry again.
pub(super) fn refused(
    conn: &Connection,
    bound: &state::Bound,
    row: &QueuedWrite,
    (catalog, _): (&Catalog, &EdgeTypes),
) -> Result<BTreeMap<String, Apart>> {
    let Some(item) = server_item(conn, &bound.item_id)? else {
        return Ok(BTreeMap::new());
    };
    let edit = Waiting::of(conn, row)?;
    let ground = Ground::of(conn, &item, (&bound.path, &bound.bases), catalog)?;
    Ok(edit
        .changes
        .keys()
        .chain(&edit.clears)
        .map(|field| {
            let at = ground.beneath(&edit, field);
            (field.clone(), ground.apart(field, at, true))
        })
        .collect())
}

// Whether the item holds everything that an edit changed.
pub(super) fn item_has(conn: &Connection, row: &QueuedWrite, item: &str) -> Result<bool> {
    let Some(item) = server_item(conn, item)? else {
        return Ok(false);
    };
    let held = serde_json::to_value(&item)?;
    Ok(changed_by(conn, row)?.iter().all(|field| match field {
        Field::Property(name) | Field::Removed(name) => same(
            present(item.properties.get(name)),
            present(row.body["properties"].get(name)),
        ),
        line => held[line.name()] == row.body[line.name()],
    }))
}

pub(super) fn carries(body: &Value, field: &Field) -> bool {
    match field {
        Field::Property(name) | Field::Removed(name) => {
            crate::store::replaces_properties(body) || named_by(body).contains(name)
        }
        line => body.get(line.name()).is_some(),
    }
}

pub(super) fn changed_by(conn: &Connection, row: &QueuedWrite) -> Result<BTreeSet<Field>> {
    let edit = Waiting::of(conn, row)?;
    let set = edit.changes.into_iter().map(|(name, _)| name);
    let mut fields: BTreeSet<Field> = set.map(Field::Property).collect();
    fields.extend(edit.clears.into_iter().map(Field::Removed));
    let own = Field::OWN.into_iter();
    fields.extend(own.filter(|line| carries(&row.body, line)));
    Ok(fields)
}

// folder-documents/refused-edit-replaced
pub(super) fn end_refused(
    conn: &Connection,
    bound: &mut state::Bound,
    file: &Scanned,
    types: (&Catalog, &EdgeTypes),
) -> Result<()> {
    // The answer to new bytes says what became of the refused ones.
    if bound.blob.is_some() && !bound.took(&file.hash) {
        return Ok(());
    }
    let mut now = bound.clone();
    now.path.clone_from(&file.key);
    if bound.blob.is_none() {
        now.presentation = Some(file.document().presentation());
    }
    let Some(item) = server_item(conn, &bound.item_id)? else {
        return Ok(());
    };
    let Some(shown) = shown_in(&now, &item.r#type, types) else {
        return Ok(());
    };
    let ground = Ground::of(conn, &item, (&now.path, &now.bases), types.0)?;
    let front = now
        .presentation
        .as_ref()
        .filter(|_| carries_frontmatter(Path::new(&now.path)));
    let lines = front
        .and_then(|shown| fields::read(shown.front(), types.1).ok())
        .unwrap_or_default()
        .lines;
    let stands = |field: &Field| match field {
        Field::Property(name) if shown.contains_key(name) || *name == ground.title => {
            !ground.shows(name, shown.get(name))
        }
        Field::Removed(name) if front.is_some() && !shown.contains_key(name) => {
            !ground.shows(name, None)
        }
        Field::Property(_) | Field::Removed(_) => false,
        Field::Type => lines.r#type.as_ref().is_some_and(|to| *to != item.r#type),
        Field::Tier => lines.tier.is_some() && lines.tier != item.tier,
        Field::OccurredAt => {
            let time = lines.occurred_at.as_ref();
            time.is_some_and(|to| *to != item.occurred_at)
        }
    };
    for refused in &mut bound.writes.refused {
        if refused.change == state::Change::Edit && refused.fields.is_empty() {
            let every = shown.keys().cloned().map(Field::Property);
            refused.fields.extend(every.chain(Field::OWN));
        }
        refused.fields.retain(stands);
    }
    bound
        .writes
        .refused
        .retain(|refused| refused.change != state::Change::Edit || !refused.fields.is_empty());
    Ok(())
}

// The version new bytes of a file item are based on, where it is not the one the copy holds.
pub(super) fn bytes_base(
    conn: &Connection,
    bound: &state::Bound,
    item: &Item,
    catalog: &Catalog,
) -> Result<Option<At>> {
    let shown = bound.blob.clone().map(Value::String);
    let ground = Ground::of(conn, item, (&bound.path, &bound.bases), catalog)?;
    let base = ground.base(BYTES_FIELD, shown.as_ref());
    Ok(base.map(|base| as_queued(base, ground.unheard.is_some())))
}

// What a new name alone records of a file item's refused bytes: the file doesn't show what the item holds now.
pub(super) fn bytes_apart(
    conn: &Connection,
    bound: &state::Bound,
    item: &Item,
    catalog: &Catalog,
) -> Result<BTreeMap<String, Apart>> {
    let shown = bound.blob.clone().map(Value::String);
    let ground = Ground::of(conn, item, (&bound.path, &bound.bases), catalog)?;
    if ground.shows(BYTES_FIELD, shown.as_ref()) {
        return Ok(BTreeMap::new());
    }
    let apart = match ground.apart.get(BYTES_FIELD) {
        Some(apart) => apart.clone(),
        None => {
            let at = ground
                .known
                .clone()
                .filter(|(version, _)| *version < ground.item.version);
            ground.apart(BYTES_FIELD, at, false)
        }
    };
    Ok(BTreeMap::from([(BYTES_FIELD.to_string(), apart)]))
}

// The newest version whose bytes the file showed.
pub(super) fn bytes_known_at(known: &super::bases::Generation) -> i64 {
    known
        .apart
        .get(BYTES_FIELD)
        .map_or(known.version, |apart| apart.version)
}
