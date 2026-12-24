use std::collections::{BTreeMap, BTreeSet};

use marfa_rules::number::same_value;
use rusqlite::Connection;

use super::bases::{Apart, Bases, print_at};
use super::edge_types::EdgeTypes;
use super::{
    Catalog, Item, Map, Path, Result, Value, bytes_of, carries_frontmatter, document, fields,
    name_of, names, state,
};
use crate::model::{BlockedReason, QueuedWrite, WriteKind};

const BYTES_FIELD: &str = "blob_ref";

fn same(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => same_value(a, b),
        (None, None) => true,
        _ => false,
    }
}

/// The properties a document at `path` shows, its body among them.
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

fn of_bytes(blob: &str) -> Map<String, Value> {
    Map::from_iter([(BYTES_FIELD.to_string(), Value::String(blob.into()))])
}

/// An edit of the item that waits, with what it still changes.
struct Waiting {
    /// The server answered it and settled nothing, so a later save does not follow it.
    stuck: bool,
    /// Held for the person, whose next step it waits on.
    in_conflict: bool,
    version: i64,
    print: Option<String>,
    changes: Map<String, Value>,
    clears: Vec<String>,
    read: Map<String, Value>,
    /// Whether `changes` names no property the edit sends as an older version held it.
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
            in_conflict: row.blocked_reason() == Some(BlockedReason::ConflictUnresolved),
            version: row.base_version.unwrap_or(0),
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

/// A version of the item and its fingerprint.
pub(super) type At = (i64, Option<String>);

/// What tells which version a save of a field is based on: the newest whose value of it the file showed.
pub(super) struct Ground {
    /// The server's item, beneath whatever waits.
    item: Item,
    print: Option<String>,
    waiting: Vec<Waiting>,
    apart: BTreeMap<String, Apart>,
    /// What the file was last known as, whatever waits.
    known: Option<At>,
    title: String,
    name: String,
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
        for row in crate::store::waiting_writes_for_item(conn, &item.id)? {
            if matches!(row.kind, WriteKind::UpdateItem | WriteKind::CreateItem) {
                waiting.push(Waiting::of(conn, &row)?);
            }
        }
        Ok(Ground {
            print: print_at(conn, &item.id, beneath.version)?,
            waiting,
            apart: bases
                .latest()
                .map(|latest| latest.apart.clone())
                .unwrap_or_default(),
            known: bases
                .last_known()
                .map(|known| (known.version, known.fingerprint.clone())),
            title: fields::title_field(catalog, &beneath.r#type).into(),
            name: name_of(path).into(),
            item: beneath,
        })
    }

    fn held(&self, field: &str) -> Option<&Value> {
        self.item.properties.get(field)
    }

    /// Whether the field is the title of `item`, and the file shows it by its name alone.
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

    /// The version `edit` was made from, unless the item still holds the value of the field that `edit` read.
    fn beneath(&self, edit: &Waiting, field: &str) -> Option<At> {
        let stands = !edit.read.is_empty() && same(present(edit.read.get(field)), self.held(field));
        (!stands).then(|| (edit.version, edit.print.clone()))
    }

    /// Whether a later save carries the edit's change again: the server can still refuse the edit, or is never sent it as it stands.
    fn repeats(&self, edit: &Waiting, field: &str) -> bool {
        edit.known && !edit.in_conflict && (!edit.stuck || self.beneath(edit, field).is_none())
    }

    /// The version a change of the field from `shown` is based on, where it is not the one the copy holds.
    pub(super) fn base(&self, field: &str, shown: Option<&Value>) -> Option<At> {
        let carrying = self.carrying(field);
        if carrying.is_some_and(|edit| !edit.stuck) || self.shows(field, shown) {
            return None;
        }
        let found = match (carrying, self.apart.get(field)) {
            (Some(edit), _) => self.beneath(edit, field),
            (None, Some(apart)) => Some((apart.version, apart.fingerprint.clone())),
            (None, None) => self.known.clone(),
        };
        found.filter(|(version, _)| (1..self.item.version).contains(version))
    }

    fn apart(&self, at: Option<At>, owed: bool) -> Apart {
        let (version, fingerprint) = at.unwrap_or_else(|| (self.item.version, self.print.clone()));
        Apart {
            version,
            fingerprint,
            owed,
        }
    }

    /// The fields a pull writes as a waiting edit asks for them, where the server's item holds them otherwise.
    fn laid_over(&self, shown: &Map<String, Value>) -> BTreeMap<String, Apart> {
        let mut apart = BTreeMap::new();
        for edit in self.waiting.iter().filter(|edit| edit.version > 0) {
            for field in edit.changes.keys().chain(&edit.clears) {
                if !self.shows(field, shown.get(field)) {
                    apart.insert(field.clone(), self.apart(self.beneath(edit, field), false));
                }
            }
        }
        apart
    }
}

/// A recorded read names a property the item did not hold as null.
fn present(value: Option<&Value>) -> Option<&Value> {
    value.filter(|value| !value.is_null())
}

/// One edit of a save: the changed fields based on one version.
struct Part {
    /// None for the version the copy holds.
    base: Option<At>,
    properties: Map<String, Value>,
    clears: Vec<String>,
    /// What the file showed of each field before, null where it showed none.
    shown: Map<String, Value>,
}

/// A save as what the person changed since the file last showed it.
pub(super) struct Changed {
    /// The one on the version the copy holds first.
    parts: Vec<Part>,
    /// Whether the file shows a field otherwise than the version the save would name holds it, so only `parts` may be sent.
    pub(super) apart: bool,
    left: BTreeMap<String, Apart>,
    held: Apart,
}

impl Changed {
    fn fields<'a>(&'a self, part: &'a Part) -> impl Iterator<Item = (String, Apart)> + 'a {
        let apart = match &part.base {
            Some((version, fingerprint)) => Apart {
                version: *version,
                fingerprint: fingerprint.clone(),
                owed: false,
            },
            None => self.held.clone(),
        };
        part.properties
            .keys()
            .chain(&part.clears)
            .map(move |field| (field.clone(), apart.clone()))
    }

    /// What the file shows apart from the item beside what the part at `at` sends.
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

    /// The edits to queue: one at least, for what a save changes beside the properties.
    pub(super) fn edits(mut self, held: &Item, print: Option<&str>) -> Vec<Edited> {
        let current = || (held.version, print.map(str::to_string));
        if self.parts.is_empty() {
            self.parts.push(Part {
                base: None,
                properties: Map::new(),
                clears: Vec::new(),
                shown: Map::new(),
            });
        }
        let apart: Vec<_> = (0..self.parts.len()).map(|at| self.beside(at)).collect();
        self.parts
            .into_iter()
            .zip(apart)
            .map(|(part, apart)| Edited {
                read: part.base.is_some().then_some(part.shown),
                base: part.base.unwrap_or_else(current),
                properties: part.properties,
                clears: part.clears,
                apart,
            })
            .collect()
    }

    /// Every changed field, for a save that nothing took.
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

/// An edit a save queues.
pub(super) struct Edited {
    pub(super) base: At,
    pub(super) properties: Map<String, Value>,
    pub(super) clears: Vec<String>,
    /// What the file showed of each field, where that isn't what the copy holds.
    pub(super) read: Option<Map<String, Value>>,
    /// What the file shows apart from the item beside the edit.
    pub(super) apart: BTreeMap<String, Apart>,
}

/// A save of a bound document, as `Folder::changed` compares it.
pub(super) struct Save<'a> {
    pub(super) bound: &'a state::Bound,
    /// The copy's item, with every waiting write laid over.
    pub(super) item: &'a Item,
    pub(super) now: &'a Map<String, Value>,
    pub(super) line: Option<i64>,
    /// The title property, where the file's new name changes it.
    pub(super) retitled: Option<&'a str>,
}

/// folder-documents/version-merged-diff: what a save changes of what the file last showed. None where no text of the file is recorded.
pub(super) fn changed(
    conn: &Connection,
    save: &Save<'_>,
    (catalog, edge_types): (&Catalog, &EdgeTypes),
) -> Result<Option<Changed>> {
    let Save {
        bound,
        item,
        now,
        line,
        retitled,
    } = save;
    let Some(presentation) = &bound.presentation else {
        return Ok(None);
    };
    let ground = Ground::of(conn, item, (&bound.path, &bound.bases), catalog)?;
    let shown = shown_by(
        presentation,
        &bound.path,
        &item.r#type,
        (catalog, edge_types),
    );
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
    apart |= waits && ground.waiting.iter().any(|edit| edit.stuck);
    let mut untouched = Vec::new();
    for field in names {
        let (was, is) = (shown.get(field), now.get(field));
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
        let changes = !same(was, is) && (is.is_some() || line.is_some())
            || *retitled == Some(field.as_str())
            || ground.apart.get(field).is_some_and(|apart| apart.owed);
        let carrying = ground.carrying(field);
        let base = if changes && same(present(is), present(held)) {
            left.remove(field);
            if carrying.is_none() {
                continue;
            }
            None
        } else if changes {
            ground.base(field, was)
        } else if carrying
            .is_some_and(|edit| edit.sets(field) == is.is_some() && ground.repeats(edit, field))
        {
            None
        } else {
            untouched.push(field);
            continue;
        };
        left.remove(field);
        let part = match parts.iter_mut().find(|part| part.base == base) {
            Some(part) => part,
            None => parts.push_mut(Part {
                base,
                properties: Map::new(),
                clears: Vec::new(),
                shown: Map::new(),
            }),
        };
        part.shown
            .insert(field.clone(), was.cloned().unwrap_or(Value::Null));
        match is {
            Some(value) => {
                part.properties.insert(field.clone(), value.clone());
            }
            None => part.clears.push(field.clone()),
        }
    }
    parts.sort_by_key(|part| part.base.as_ref().map(|(version, _)| *version));
    let older = parts.iter().any(|part| part.base.is_some());
    for field in untouched {
        let shows = ground.shows(field, shown.get(field));
        if !left.contains_key(field) && (older || !shows) {
            let at = ground.base(field, shown.get(field));
            left.insert(field.clone(), ground.apart(at, false));
        }
    }
    Ok(Some(Changed {
        parts,
        apart,
        left,
        held: ground.apart(None, false),
    }))
}

/// The fields a pull writes into the file otherwise than the server's item holds them, for an edit that waits.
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

/// What the file of `bound` shows, as the properties of an item of `r#type`: a file item's bytes stand for it.
fn shown_in(
    bound: &state::Bound,
    r#type: &str,
    types: (&Catalog, &EdgeTypes),
) -> Option<Map<String, Value>> {
    if let Some(blob) = &bound.blob {
        return Some(of_bytes(blob));
    }
    let presentation = bound.presentation.as_ref()?;
    Some(shown_by(presentation, &bound.path, r#type, types))
}

/// An answer to an edit from a file.
pub(super) struct Answer<'a> {
    pub(super) write: &'a str,
    pub(super) sent: &'a Value,
    pub(super) base: Option<At>,
    pub(super) at: At,
    /// The item as answered, where it is known.
    pub(super) item: Option<&'a Item>,
    /// The server kept an earlier edit from the same file over this one.
    pub(super) conflicts_with_own: bool,
}

/// folder-documents/version-field-base: what the file shows otherwise than the answer left the item.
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
    let before = bound
        .bases
        .held
        .iter()
        .find(|generation| generation.write() == Some(answer.write))
        .map(|sent| sent.apart.clone())
        .unwrap_or_default();
    let title = fields::title_field(catalog, &r#type);
    let empty = Map::new();
    let held = answer.item.map_or(&empty, |item| &item.properties);
    let mut names: BTreeSet<&String> = shown.keys().collect();
    if bound.blob.is_none() && carries_frontmatter(Path::new(&bound.path)) {
        names.extend(held.keys());
    }
    let changed = named_by(answer.sent);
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
        let own = answer.conflicts_with_own && changed.contains(field);
        let at = match before.get(field) {
            _ if own => Some(answer.at.clone()),
            Some(before) => Some((before.version, before.fingerprint.clone())),
            None => answer.base.clone(),
        };
        let (version, fingerprint) = at.unwrap_or_else(|| answer.at.clone());
        apart.insert(
            field.clone(),
            Apart {
                version,
                fingerprint,
                owed: own,
            },
        );
    }
    Ok(apart)
}

/// The properties an edit's body sets or clears.
pub(super) fn named_by(body: &Value) -> BTreeSet<String> {
    let set = body.get("properties").and_then(Value::as_object);
    set.into_iter()
        .flat_map(Map::keys)
        .cloned()
        .chain(crate::store::cleared(body).map(str::to_string))
        .collect()
}

/// What a refused edit changed, for the next save to carry again.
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
            (field.clone(), ground.apart(at, true))
        })
        .collect())
}

/// The version new bytes of a file item are based on, where it is not the one the copy holds.
pub(super) fn bytes_base(
    conn: &Connection,
    bound: &state::Bound,
    item: &Item,
    catalog: &Catalog,
) -> Result<Option<At>> {
    let shown = bound.blob.clone().map(Value::String);
    Ok(
        Ground::of(conn, item, (&bound.path, &bound.bases), catalog)?
            .base(BYTES_FIELD, shown.as_ref()),
    )
}
