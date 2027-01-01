use crate::store::Cached;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::fields;
use crate::error::CoreError;
use crate::model::{ItemState, QueuedWrite, Verdict, WriteKind};
use crate::store::now_iso;
use marfa_rules::catalog::End;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bound {
    pub path: String,
    pub item_id: String,
    pub identity: Option<String>,
    /// The volume the file was last read on.
    pub volume: Volume,
    pub content_hash: String,
    pub presentation: Option<super::document::Presentation>,
    pub blob: Option<String>,
    /// The bytes the folder itself last wrote here, hashed; a pull removes only a file it wrote.
    pub written_hash: Option<String>,
    pub links: Vec<String>,
    /// Kept apart from `links`: an embed new to the body attaches an outside file, a link does not.
    pub embeds: Vec<String>,
    pub lines: Vec<Line>,
    pub edit_line: Option<i64>,
    pub held: Option<super::Hold>,
    pub writes: Writes,
    pub bases: super::bases::Bases,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Volume {
    /// The folder's own.
    Own,
    /// Another, mounted on the directory `at` of the folder.
    Mounted { id: String, at: String },
    /// The store is older than the record, and no scan has read the file since.
    Unrecorded,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Writes {
    pub save: i64,
    pub queued: Vec<Queued>,
    pub refused: Vec<Refused>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landing: Option<Landing>,
    /// A title sent beside the file's bytes while its title line was left as it was: the line is no edit while it shows that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deferred_title: Option<DeferredTitle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejudge: Option<Rejudge>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub refused_lookups: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unattached: Vec<String>,
    /// The path a renamed file left, until the scan that sends the rename binds the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renamed_from: Option<String>,
    /// The item bound at the path until this held file replaced it, given a file beside once judging takes the file as its own item's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beside: Option<String>,
    /// The queued edge writes the links and embeds of the body asked for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub linked: Vec<String>,
    /// A conflicted copy took the body, and its edges are to be brought to the body's links and embeds. Holds the links and embeds of the text the server read them from, where the binding's `links` and `embeds` don't name them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub links_due: Option<String>,
    /// A pull read text in the recorded bytes that the record does not say, so they are sent as an edit.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub misread: bool,
    /// The embeds of the document that no bound file answered when its edges were last worked out, or all of them and an empty name until a scan has worked out the edges of its last save.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub awaited: Vec<Awaited>,
    /// The requests a file that left waits for, on their way to the folder it is in; never recorded.
    #[serde(skip)]
    pub(crate) repeats: Vec<crate::store::Repeat>,
    /// The tag record that goes with `repeats`; never recorded here.
    #[serde(skip)]
    pub(super) tags: Option<super::shown::TagRecord>,
}

/// What an embed names, as `marfa_rules::resolve::read_as` reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Awaited {
    pub name: String,
    pub by_name: bool,
}

impl Writes {
    /// No scan has worked out the edges of the last save: `embeds::every_awaited`.
    pub fn edges_due(&self) -> bool {
        self.awaited.iter().any(|embed| embed.name.is_empty())
    }

    pub fn refused_state(&self) -> Option<&Refused> {
        self.refused
            .iter()
            .find(|entry| matches!(entry.change, Change::State(_)))
    }

    pub fn refused_edit(&self) -> bool {
        self.refused
            .iter()
            .any(|entry| entry.change == Change::Edit)
    }

    pub fn refuses(&self, field: &Field) -> bool {
        self.refused
            .iter()
            .any(|entry| entry.fields.contains(field))
    }

    pub fn placement_refused(&self) -> bool {
        self.refused
            .iter()
            .any(|entry| entry.change == Change::InitialPlacement)
    }

    pub fn keep_refused(&mut self, refused: Refused) {
        if self
            .refused
            .iter()
            .any(|held| held.save > refused.save && refused.change.supersedes(&held.change))
        {
            return;
        }
        self.replace_refused(&refused.change, refused.save, |field| {
            refused.fields.contains(field)
        });
        self.refused.push(refused);
    }

    /// Lets go of what a write replaces of the refusals up to the save `last`, a refused edit field by field.
    pub fn replace_refused(
        &mut self,
        change: &Change,
        last: i64,
        carries: impl Fn(&Field) -> bool,
    ) {
        self.refused.retain_mut(|held| {
            if held.save > last {
                return true;
            }
            if (change, &held.change) == (&Change::Edit, &Change::Edit) {
                let unnamed = held.fields.is_empty();
                held.fields.retain(|field| !carries(field));
                return unnamed || !held.fields.is_empty();
            }
            !change.supersedes(&held.change)
        });
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rejudge {
    Moved(String),
    FileChanged,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeferredTitle {
    pub field: String,
    pub shown: serde_json::Value,
}

/// A write bound before its bytes land, so a write a crash cut off can be undone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Landing {
    pub before: Option<Box<Bound>>,
}

pub(crate) fn settled(row: &Bound, root: &crate::directory::Directory) -> Option<Option<Bound>> {
    let landing = row.writes.landing.as_ref()?;
    let found = match root.read(std::path::Path::new(&row.path)) {
        Ok(found) => Some(hash(&found)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return None,
    };
    if found.as_deref() == Some(row.content_hash.as_str()) {
        let mut landed = row.clone();
        landed.writes.landing = None;
        return Some(Some(landed));
    }
    Some(landing.before.as_deref().cloned())
}

/// Recover landed writes before a scan mistakes them for edits or deletions.
pub(crate) fn settle_landings(
    conn: &Connection,
    root: &crate::directory::Directory,
    waiting: &std::collections::HashSet<String>,
) -> Result<(), CoreError> {
    let landing = bound_landing(conn)?;
    let landing_paths: std::collections::HashSet<&str> =
        landing.iter().map(|row| row.path.as_str()).collect();
    for row in &landing {
        if waiting.contains(&row.path) {
            continue;
        }
        match settled(row, root) {
            None => {}
            Some(Some(settled)) => {
                bind(conn, &settled)?;
                let mut landed = row.clone();
                landed.writes.landing = None;
                if settled != landed {
                    continue;
                }
                for left in every_bound_to_item(conn, &row.item_id)?
                    .iter()
                    .filter(|left| {
                        left.path != row.path && !landing_paths.contains(left.path.as_str())
                    })
                {
                    if root
                        .read(std::path::Path::new(&left.path))
                        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
                    {
                        unbind(conn, &left.path)?;
                        journal_clear(conn, &left.path, &left.item_id)?;
                    }
                }
            }
            Some(None) => {
                unbind(conn, &row.path)?;
                journal_clear(conn, &row.path, &row.item_id)?;
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Queued {
    pub id: String,
    pub save: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<i64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub default: bool,
}

impl Bound {
    /// Whether the file's bytes, or what they say, are still to be sent.
    pub fn untaken(&self) -> bool {
        self.content_hash == UNTAKEN || self.writes.misread
    }

    /// Whether the item may lack a change of the file, as `drain::left_unsent` gives the binding of one that left.
    pub(super) fn carries_unsent(&self) -> bool {
        self.content_hash == UNTAKEN || !self.writes.repeats.is_empty()
    }

    /// Whether bytes of this hash are the recorded ones, with nothing in them still to be sent.
    pub fn took(&self, hash: &str) -> bool {
        self.content_hash == hash && !self.writes.misread
    }

    pub fn holds_refusal(&self) -> bool {
        self.writes
            .refused
            .iter()
            .any(|refused| !matches!(refused.change, Change::DefaultEdge { .. }))
    }

    pub fn agreed_blob(&self, blob: &str) -> Option<bool> {
        let agreed = self.blob.as_deref()?;
        let name = |hash: &str| crate::blob::named(hash).unwrap_or_else(|_| hash.to_string());
        Some(name(agreed) == name(blob))
    }

    /// folder-files/unproven-held: never deleted, moved or renamed for its file.
    pub fn unproven(&self) -> bool {
        self.held.as_ref().is_some_and(super::Hold::unproven)
    }

    pub fn spent(&self) -> Option<i64> {
        self.writes
            .queued
            .iter()
            .filter_map(|queued| queued.line)
            .chain(self.edit_line)
            .max()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Refused {
    pub change: Change,
    pub save: i64,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// What still stands of a refused edit. One that names none, as an earlier version recorded it, stands for all that the file shows.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub fields: BTreeSet<Field>,
    /// The queued write the server refused; a refusal of the copy's own checks names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write: Option<String>,
    /// Where the server's log stood when it refused an edge create: `folder-sync/refused-edge-line-met`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<After>,
}

impl Refused {
    /// A refusal of the copy's own checks.
    pub fn by_copy(change: Change, save: i64, error: &CoreError) -> Refused {
        Refused {
            change,
            save,
            reason: super::local_refusal_reason(error),
            code: error.local().map(|(code, _)| code.to_string()),
            fields: BTreeSet::new(),
            write: None,
            after: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Property(String),
    Removed(String),
    Type,
    Tier,
    OccurredAt,
}

impl Field {
    pub const OWN: [Field; 3] = [Field::Type, Field::Tier, Field::OccurredAt];

    pub fn name(&self) -> &str {
        match self {
            Field::Property(name) | Field::Removed(name) => name,
            Field::Type => fields::TYPE_FIELD,
            Field::Tier => fields::TIER_FIELD,
            Field::OccurredAt => fields::OCCURRED_AT_FIELD,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct After {
    pub instance: String,
    pub head: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Edit,
    AddTag(String),
    RemoveTag(String),
    State(ItemState),
    InitialPlacement,
    Edge { line: Line, shown: bool },
    DefaultEdge { line: Line, file: bool },
}

impl Change {
    /// Whether the file's bytes show the change.
    pub fn shown(&self) -> bool {
        !matches!(self, Change::InitialPlacement | Change::DefaultEdge { .. })
    }

    pub fn supersedes(&self, refused: &Change) -> bool {
        match (self, refused) {
            (Change::State(_), Change::State(_))
            | (Change::InitialPlacement, Change::InitialPlacement) => true,
            (
                Change::AddTag(tag) | Change::RemoveTag(tag),
                Change::AddTag(was) | Change::RemoveTag(was),
            ) => tag == was,
            (Change::Edge { line, .. }, Change::Edge { line: was, .. })
            | (Change::DefaultEdge { line, .. }, Change::DefaultEdge { line: was, .. }) => {
                line == was
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct Line {
    pub edge_type: String,
    pub end: End,
    pub other: String,
}

const HASH_START: u64 = 0xcbf2_9ce4_8422_2325;

fn hash_chunk(mut sum: u64, bytes: &[u8]) -> u64 {
    for byte in bytes {
        sum ^= u64::from(*byte);
        sum = sum.wrapping_mul(0x0000_0100_0000_01b3);
    }
    sum
}

pub fn hash(bytes: &[u8]) -> String {
    format!("{:016x}", hash_chunk(HASH_START, bytes))
}

/// A `content_hash` no file's bytes hash to: the file holds a save the server did not take.
pub const UNTAKEN: &str = "untaken";

/// Marks each file of the item as holding a save the server did not take, so its bytes are sent again.
pub(crate) fn untake(conn: &Connection, item_id: &str) -> Result<(), CoreError> {
    for sql in [
        "UPDATE folder_files SET content_hash = ?2 WHERE item_id = ?1",
        "UPDATE folder_carried SET content_hash = ?2 WHERE item_id = ?1",
    ] {
        conn.execute_cached(sql, [item_id, UNTAKEN])?;
    }
    Ok(())
}

/// Also pins the item's row, so the copy keeps it whatever the query says
/// of it, and ends a removal record at the path unless the same item was bound there.
/// Ends the item's carried record and any question held for it at another path: it has a file again.
pub fn bind(conn: &Connection, bound: &Bound) -> Result<(), CoreError> {
    // One step: a stop between the record's end and the binding would leave the item with neither.
    conn.execute_batch("SAVEPOINT folder_bind")?;
    let bind =
        bind_in_step(conn, bound).and_then(|()| Ok(conn.execute_batch("RELEASE folder_bind")?));
    if bind.is_err() {
        // SQLite can have rolled back by itself, with no savepoint left: the first error is the one to report.
        let _ = conn.execute_batch("ROLLBACK TO folder_bind; RELEASE folder_bind");
    }
    bind
}

fn bind_in_step(conn: &Connection, bound: &Bound) -> Result<(), CoreError> {
    let before = bound_at(conn, &bound.path)?;
    crate::store::pin(conn, &bound.item_id)?;
    conn.execute_cached(
        "DELETE FROM folder_carried WHERE item_id = ?1",
        [&bound.item_id],
    )?;
    conn.execute_cached(
        "DELETE FROM folder_journal
          WHERE kept = 'unsure' AND item_id = ?1 AND path <> ?2
            AND NOT EXISTS (SELECT 1 FROM folder_files f
                             WHERE f.path = folder_journal.path AND f.item_id = ?1)",
        [&bound.item_id, &bound.path],
    )?;
    conn.execute_cached(
        "INSERT INTO folder_files (path, item_id, identity, content_hash, written_hash, links, edge_lines, edit_line, writes, presentation, blob, seen_at, embeds, bases, hold, hold_detail, volume)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
         ON CONFLICT (path) DO UPDATE SET
           item_id = excluded.item_id,
           identity = excluded.identity,
           content_hash = excluded.content_hash,
           written_hash = excluded.written_hash,
           links = excluded.links,
           edge_lines = excluded.edge_lines,
           edit_line = excluded.edit_line,
           writes = excluded.writes,
           presentation = excluded.presentation,
           blob = excluded.blob,
           seen_at = excluded.seen_at,
           embeds = excluded.embeds,
           bases = excluded.bases,
           hold = excluded.hold,
           hold_detail = excluded.hold_detail,
           volume = excluded.volume",
        params![
            bound.path,
            bound.item_id,
            bound.identity,
            bound.content_hash,
            bound.written_hash,
            serde_json::to_string(&bound.links).unwrap_or_else(|_| "[]".into()),
            serde_json::to_string(&bound.lines).unwrap_or_else(|_| "[]".into()),
            bound.edit_line,
            serde_json::to_string(&bound.writes).unwrap_or_else(|_| "{}".into()),
            bound.presentation.as_ref().map(serde_json::to_string).transpose().map_err(|error| CoreError::Store(error.to_string()))?,
            bound.blob,
            now_iso(),
            serde_json::to_string(&bound.embeds).unwrap_or_else(|_| "[]".into()),
            bases_column(&bound.bases),
            bound.held.as_ref().map(super::Hold::kind),
            bound.held.as_ref().and_then(super::Hold::detail),
            volume_column(&bound.volume)?
        ],
    )?;
    super::shown::floor(conn, bound)?;
    if before
        .as_ref()
        .is_none_or(|before| before.item_id != bound.item_id)
    {
        clear_taken(conn, &bound.path)?;
    }
    if let Some(before) = before {
        unpin_if_unheld(conn, &before.item_id)?;
    }
    Ok(())
}

pub fn respell(conn: &Connection, bound: &Bound, path: String) -> Result<Bound, CoreError> {
    let respelled = Bound {
        path,
        ..bound.clone()
    };
    let tx = conn.unchecked_transaction()?;
    // Bound anew first, so the item is never without a binding.
    bind(&tx, &respelled)?;
    unbind(&tx, &bound.path)?;
    journal_clear(&tx, &bound.path, &bound.item_id)?;
    tx.commit()?;
    Ok(respelled)
}

/// Also ends any removal record at `path`, which belongs to the binding.
pub fn unbind(conn: &Connection, path: &str) -> Result<(), CoreError> {
    let before = bound_at(conn, path)?;
    conn.execute_cached("DELETE FROM folder_files WHERE path = ?1", [path])?;
    clear_taken(conn, path)?;
    if let Some(before) = before {
        unpin_if_unheld(conn, &before.item_id)?;
    }
    Ok(())
}

pub fn unpin_if_unheld(conn: &Connection, item_id: &str) -> Result<(), CoreError> {
    if item_in_folder(conn, item_id)? {
        return Ok(());
    }
    crate::store::forget_purged(conn, item_id)?;
    let key = format!("{EDGE_END}{item_id}");
    match crate::store::meta_get(conn, &key)? {
        Some(end) if end != ABSENT => crate::store::meta_set(conn, &key, MADE),
        _ => crate::store::unpin(conn, item_id).map(|_| ()),
    }
}

const EDGE_END: &str = "folder_edge_end:";
const MADE: &str = "made";
// The server answered that it does not hold the item or will not show it, which stands until it gives the item. The folder has no pin on it.
const ABSENT: &str = "absent";

/// A key range rather than `LIKE`, so the key's index answers it; `prefix` must end in `:`, the byte just below `;`.
fn under(conn: &Connection, prefix: &str) -> Result<Vec<(String, String)>, CoreError> {
    let above = format!("{}{}", &prefix[..prefix.len() - 1], ';');
    let mut statement =
        conn.prepare("SELECT key, value FROM meta WHERE key >= ?1 AND key < ?2 ORDER BY key")?;
    let rows = statement.query_map(params![prefix, above], |row| Ok((row.get(0)?, row.get(1)?)))?;
    let mut found = Vec::new();
    for row in rows {
        let (key, value): (String, String) = row?;
        found.push((key[prefix.len()..].to_string(), value));
    }
    Ok(found)
}

/// A removal records its intent before the file leaves its path.
const TAKEN: &str = "folder_taken:";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Taken {
    /// Keeps recovery from unbinding another item at the same path.
    pub(crate) item_id: String,
    pub(crate) at: (u64, u64),
    pub(crate) born: Option<u128>,
}

pub(crate) fn set_taken(conn: &Connection, path: &str, taken: &Taken) -> Result<(), CoreError> {
    let value =
        serde_json::to_string(taken).map_err(|error| CoreError::Store(error.to_string()))?;
    crate::store::meta_set(conn, &format!("{TAKEN}{path}"), &value)
}

pub(crate) fn clear_taken(conn: &Connection, path: &str) -> Result<(), CoreError> {
    crate::store::meta_delete(conn, &format!("{TAKEN}{path}"))
}

/// An unreadable record still identifies its path by its key.
pub(crate) fn taken(conn: &Connection) -> Result<Vec<(String, Option<Taken>)>, CoreError> {
    Ok(under(conn, TAKEN)?
        .into_iter()
        .map(|(path, value)| (path, serde_json::from_str(&value).ok()))
        .collect())
}

pub(crate) fn taken_at(conn: &Connection, path: &str) -> Result<Option<Option<Taken>>, CoreError> {
    Ok(crate::store::meta_get(conn, &format!("{TAKEN}{path}"))?
        .map(|value| serde_json::from_str(&value).ok()))
}

const MOVED_FROM: &str = "folder_moved_from:";

const MOVED_FROM_KEPT: usize = 8;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MovedFrom {
    pub paths: Vec<String>,
    pub version: i64,
}

pub fn note_moved_from(
    conn: &Connection,
    item_id: &str,
    path: &str,
    version: i64,
) -> Result<(), CoreError> {
    let mut paths = moved_from_of(conn, item_id)?
        .map(|moved| moved.paths)
        .unwrap_or_default();
    paths.retain(|kept| kept != path);
    paths.push(path.to_string());
    paths.drain(..paths.len().saturating_sub(MOVED_FROM_KEPT));
    let value = serde_json::to_string(&MovedFrom { paths, version })
        .map_err(|error| CoreError::Store(error.to_string()))?;
    crate::store::meta_set(conn, &format!("{MOVED_FROM}{item_id}"), &value)
}

fn moved_from_of(conn: &Connection, item_id: &str) -> Result<Option<MovedFrom>, CoreError> {
    Ok(
        crate::store::meta_get(conn, &format!("{MOVED_FROM}{item_id}"))?
            .and_then(|value| serde_json::from_str(&value).ok()),
    )
}

pub fn clear_moved_from(conn: &Connection, item_id: &str) -> Result<(), CoreError> {
    crate::store::meta_delete(conn, &format!("{MOVED_FROM}{item_id}"))
}

pub fn moved_from(conn: &Connection) -> Result<HashMap<String, MovedFrom>, CoreError> {
    Ok(under(conn, MOVED_FROM)?
        .into_iter()
        .filter_map(|(item, value)| Some((item, serde_json::from_str(&value).ok()?)))
        .collect())
}

const LEFT_AT: &str = "folder_left_at:";

pub fn unsent(write: &QueuedWrite) -> bool {
    matches!(write.verdict, None | Some(Verdict::Blocked))
}

pub fn moves(write: &QueuedWrite, folder: &str) -> bool {
    matches!(write.kind, WriteKind::CreateEdge | WriteKind::UpdateEdge)
        && write.to_id.as_deref() == Some(folder)
        && write.body["properties"]
            .get(super::placement::PATH_PROPERTY)
            .is_some()
}

/// Notes the file leaves `path` before the write that sends its move or delete is queued.
pub fn note_left(
    conn: &Connection,
    folder: &str,
    item_id: &str,
    path: &str,
) -> Result<(), CoreError> {
    for (item, _) in under(conn, LEFT_AT)? {
        let leaving = crate::store::waiting_writes_for_item(conn, &item)?
            .iter()
            .any(|write| unsent(write) && (write.kind.deletes_item() || moves(write, folder)));
        if !leaving {
            crate::store::meta_delete(conn, &format!("{LEFT_AT}{item}"))?;
        }
    }
    let key = format!("{LEFT_AT}{item_id}");
    if crate::store::meta_get(conn, &key)?.is_none() {
        crate::store::meta_set(conn, &key, path)?;
    }
    Ok(())
}

pub fn left_at(conn: &Connection) -> Result<HashMap<String, String>, CoreError> {
    Ok(under(conn, LEFT_AT)?.into_iter().collect())
}

const STALE_WAIT: &str = "folder_stale_wait:";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StaleWait {
    pub hash: String,
    pub reason: String,
}

pub fn set_stale_wait(conn: &Connection, path: &str, wait: &StaleWait) -> Result<(), CoreError> {
    let value = serde_json::to_string(wait).map_err(|error| CoreError::Store(error.to_string()))?;
    crate::store::meta_set(conn, &format!("{STALE_WAIT}{path}"), &value)
}

pub fn clear_stale_wait(conn: &Connection, path: &str) -> Result<(), CoreError> {
    crate::store::meta_delete(conn, &format!("{STALE_WAIT}{path}"))
}

pub fn stale_waits(conn: &Connection) -> Result<HashMap<String, StaleWait>, CoreError> {
    Ok(under(conn, STALE_WAIT)?
        .into_iter()
        .filter_map(|(path, value)| Some((path, serde_json::from_str(&value).ok()?)))
        .collect())
}

const DISPLACED: &str = "folder_displaced:";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Displaced {
    pub(crate) dir: String,
    pub(crate) dir_at: (u64, u64),
    pub(crate) aside: String,
    pub(crate) aside_at: (u64, u64),
    pub(crate) displacement: super::landing::Displacement,
    /// folder-files/write-retained-base-apart: the generation the moved file's bytes were read from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) base: Option<super::bases::Generation>,
}

pub(crate) fn set_displaced(conn: &Connection, displaced: &Displaced) -> Result<(), CoreError> {
    let value =
        serde_json::to_string(displaced).map_err(|error| CoreError::Store(error.to_string()))?;
    crate::store::meta_set(
        conn,
        &format!("{DISPLACED}{}", displaced.displacement.id),
        &value,
    )
}

pub(crate) fn clear_displaced(conn: &Connection, id: &str) -> Result<(), CoreError> {
    crate::store::meta_delete(conn, &format!("{DISPLACED}{id}"))
}

pub(crate) fn displaced_base(
    conn: &Connection,
    id: &str,
) -> Result<Option<super::bases::Generation>, CoreError> {
    Ok(crate::store::meta_get(conn, &format!("{DISPLACED}{id}"))?
        .and_then(|value| serde_json::from_str::<Displaced>(&value).ok())
        .and_then(|displaced| displaced.base))
}

pub(crate) fn displaced(
    conn: &Connection,
) -> Result<Vec<Result<Displaced, Box<Unread>>>, CoreError> {
    Ok(under(conn, DISPLACED)?
        .into_iter()
        .map(|(id, value)| {
            serde_json::from_str(&value)
                .map_err(|_| Box::new(Unread::of(id, &value, "displacement")))
        })
        .collect())
}

pub(super) fn in_folder(place: &str) -> bool {
    std::path::Path::new(place)
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(_)))
}

impl Displaced {
    pub(crate) fn outside(&self) -> bool {
        !in_folder(&self.dir) || !in_folder(&self.aside)
    }
}

impl Retained {
    pub(crate) fn outside(&self) -> bool {
        !in_folder(&self.dir) || !in_folder(&self.aside)
    }
}

const RETAINED: &str = "folder_retained:";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Retained {
    pub(crate) dir: String,
    pub(crate) dir_at: (u64, u64),
    pub(crate) aside: String,
    pub(crate) aside_at: (u64, u64),
    pub(crate) retained: super::landing::Retained,
    /// folder-files/write-retained-base-apart: absent where the file was moved out with no generation known for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) base: Option<super::bases::Generation>,
}

pub(crate) fn set_retained(conn: &Connection, retained: &Retained) -> Result<(), CoreError> {
    let value =
        serde_json::to_string(retained).map_err(|error| CoreError::Store(error.to_string()))?;
    crate::store::meta_set(conn, &format!("{RETAINED}{}", retained.retained.id), &value)
}

pub(crate) fn clear_retained(conn: &Connection, id: &str) -> Result<(), CoreError> {
    crate::store::meta_delete(conn, &format!("{RETAINED}{id}"))
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Unread {
    pub(crate) id: String,
    pub(crate) aside: String,
    pub(crate) kept: String,
    pub(crate) from: String,
    pub(crate) hash: Option<String>,
    pub(crate) outside: bool,
}

impl Unread {
    fn of(id: String, value: &str, file: &str) -> Unread {
        let row: serde_json::Value = serde_json::from_str(value).unwrap_or_default();
        let text = |value: &serde_json::Value| value.as_str().map(str::to_string);
        let outside = [&row["dir"], &row["aside"]]
            .into_iter()
            .filter_map(serde_json::Value::as_str)
            .any(|place| !in_folder(place));
        let kept = text(&row[file]["kept"])
            .filter(|name| {
                !name.contains('/') && super::landing::is_reserved(std::path::Path::new(name))
            })
            .unwrap_or_else(|| super::landing::reserved(&id).to_string_lossy().into_owned());
        let from = text(&row["dir"])
            .zip(text(&row[file]["target"]))
            .map(|(dir, target)| super::joined(&dir, &target))
            .unwrap_or_default();
        Unread {
            hash: text(&row[file]["read"]["hash"]),
            aside: text(&row["aside"]).unwrap_or_default(),
            kept,
            from,
            outside,
            id,
        }
    }
}

pub(crate) fn retained(conn: &Connection) -> Result<Vec<Result<Retained, Box<Unread>>>, CoreError> {
    Ok(under(conn, RETAINED)?
        .into_iter()
        .map(|(id, value)| {
            serde_json::from_str(&value).map_err(|_| Box::new(Unread::of(id, &value, "retained")))
        })
        .collect())
}

pub(crate) fn any_retained(conn: &Connection) -> Result<bool, CoreError> {
    let above = format!("{}{}", &RETAINED[..RETAINED.len() - 1], ';');
    Ok(conn
        .query_row_cached(
            "SELECT 1 FROM meta WHERE key >= ?1 AND key < ?2 LIMIT 1",
            params![RETAINED, above],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

const DISCARDING: &str = "folder_discarding:";

/// The private name must be recoverable before the rename.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Discarding {
    pub(crate) id: String,
    pub(crate) aside: String,
    pub(crate) kept: String,
    pub(crate) private: String,
    pub(crate) from: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) left: Option<String>,
    // The directory the discard used: without it, no file missing at `private` proves the file gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) aside_at: Option<(u64, u64)>,
}

impl Discarding {
    fn key(&self) -> String {
        format!("{DISCARDING}{}", super::joined(&self.aside, &self.private))
    }
}

pub(crate) fn mark_discarding(
    conn: &Connection,
    discarding: Discarding,
    mark: super::landing::Mark<'_>,
) -> Result<(), CoreError> {
    let left = match mark {
        super::landing::Mark::Free => return crate::store::meta_delete(conn, &discarding.key()),
        super::landing::Mark::Moving => None,
        super::landing::Mark::Left(reason) => Some(reason.to_string()),
    };
    set_discarding(conn, &Discarding { left, ..discarding })
}

pub(crate) fn set_discarding(conn: &Connection, discarding: &Discarding) -> Result<(), CoreError> {
    let value =
        serde_json::to_string(discarding).map_err(|error| CoreError::Store(error.to_string()))?;
    crate::store::meta_set(conn, &discarding.key(), &value)
}

/// The key retains the private path even if the value cannot be read.
pub(crate) fn discarding(
    conn: &Connection,
) -> Result<Vec<(String, Option<Discarding>)>, CoreError> {
    Ok(under(conn, DISCARDING)?
        .into_iter()
        .map(|(path, value)| (path, serde_json::from_str(&value).ok()))
        .collect())
}

pub(crate) fn mark_outside(path: &str, mark: Option<&Discarding>) -> bool {
    let aside = std::path::Path::new(path)
        .parent()
        .map(|place| place.to_string_lossy().into_owned())
        .unwrap_or_default();
    !in_folder(&aside) || mark.is_some_and(|mark| !in_folder(&mark.aside))
}

pub(crate) fn clear_discarding_at(conn: &Connection, path: &str) -> Result<(), CoreError> {
    crate::store::meta_delete(conn, &format!("{DISCARDING}{path}"))
}

const KEPT: &str = "folder_kept:";

pub(crate) fn put_kept(conn: &Connection, path: &str, reason: &str) -> Result<(), CoreError> {
    crate::store::meta_set(conn, &format!("{KEPT}{path}"), reason)
}

pub(crate) fn take_kept(conn: &Connection) -> Result<Vec<(String, String)>, CoreError> {
    let kept = under(conn, KEPT)?;
    for (path, _) in &kept {
        crate::store::meta_delete(conn, &format!("{KEPT}{path}"))?;
    }
    Ok(kept)
}

pub fn edge_ends(conn: &Connection) -> Result<Vec<(String, bool)>, CoreError> {
    Ok(under(conn, EDGE_END)?
        .into_iter()
        .map(|(id, made)| (id, made == MADE))
        .collect())
}

pub fn edge_end_absent(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    Ok(crate::store::meta_get(conn, &format!("{EDGE_END}{id}"))?.as_deref() == Some(ABSENT))
}

/// The items a pull is still to read: recorded as an edge end, not in the copy, and not absent from the server.
pub fn unread_ends(conn: &Connection) -> Result<Vec<String>, CoreError> {
    let mut unread = Vec::new();
    for (id, end) in under(conn, EDGE_END)? {
        if end != ABSENT && !crate::store::item_held(conn, &id)? {
            unread.push(id);
        }
    }
    Ok(unread)
}

pub fn hold_edge_end(conn: &Connection, id: &str, made: bool) -> Result<(), CoreError> {
    crate::store::meta_set(
        conn,
        &format!("{EDGE_END}{id}"),
        if made { MADE } else { "" },
    )
}

pub fn disown_edge_end(conn: &Connection, id: &str) -> Result<(), CoreError> {
    let key = format!("{EDGE_END}{id}");
    if crate::store::meta_get(conn, &key)?.as_deref() == Some(MADE) {
        crate::store::meta_set(conn, &key, "")?;
    }
    Ok(())
}

pub fn release_edge_end(conn: &Connection, id: &str, made: bool) -> Result<(), CoreError> {
    crate::store::meta_delete(conn, &format!("{EDGE_END}{id}"))?;
    if made && !item_in_folder(conn, id)? {
        crate::store::unpin(conn, id)?;
    }
    Ok(())
}

pub fn lack_edge_end(conn: &Connection, id: &str, made: bool) -> Result<(), CoreError> {
    release_edge_end(conn, id, made)?;
    crate::store::meta_set(conn, &format!("{EDGE_END}{id}"), ABSENT)
}

/// In the order `read_bound` reads and `bindings` digests; `seen_at` is left out because every scan rewrites it.
const BOUND_COLUMNS: &str = "path, item_id, identity, content_hash, written_hash, links, edge_lines, edit_line, writes, presentation, blob, embeds, bases, hold, hold_detail, volume";

/// As `BOUND_COLUMNS`, with the carrying file's path for the binding's.
const CARRIED_COLUMNS: &str = "carrier, item_id, identity, content_hash, written_hash, links, edge_lines, edit_line, writes, presentation, blob, embeds, bases, hold, hold_detail, volume, home, since";

/// An item whose only file in the folder is one the scan holds for its name or does not send.
#[derive(Debug, Clone, PartialEq)]
pub struct Carried {
    /// The path the item was bound at when the file was found. Another item's file can stand there.
    pub home: String,
    pub since: String,
    record: Bound,
}

impl Carried {
    pub fn item_id(&self) -> &str {
        &self.record.item_id
    }

    pub fn carrier(&self) -> &str {
        &self.record.path
    }

    pub fn identity(&self) -> Option<&str> {
        self.record.identity.as_deref()
    }

    /// What the folder records of the item, at the path of the file that carries it.
    pub fn record(&self) -> &Bound {
        &self.record
    }

    /// The path the item leaves once its file has a name the folder sends.
    pub fn left(&self) -> &str {
        self.record
            .writes
            .renamed_from
            .as_deref()
            .unwrap_or(&self.home)
    }

    /// The item's binding for a claim: at the carrying file's path, or at the path of the file that stands where the item was bound.
    pub fn at(&self, path: &str) -> Bound {
        let mut bound = Bound {
            path: path.to_string(),
            ..self.record.clone()
        };
        if !marfa_rules::names::same(path, &self.home) {
            bound.writes.renamed_from = None;
        }
        bound
    }
}

fn read_carried(row: &rusqlite::Row<'_>) -> rusqlite::Result<Carried> {
    Ok(Carried {
        home: row.get(16)?,
        since: row.get(17)?,
        record: read_bound(row)?,
    })
}

pub fn every_carried(conn: &Connection) -> Result<Vec<Carried>, CoreError> {
    let mut statement = conn.prepare(&format!(
        "SELECT {CARRIED_COLUMNS} FROM folder_carried ORDER BY item_id"
    ))?;
    let rows = statement.query_map([], read_carried)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn carried(conn: &Connection, item_id: &str) -> Result<Option<Carried>, CoreError> {
    Ok(conn
        .prepare_cached(&format!(
            "SELECT {CARRIED_COLUMNS} FROM folder_carried WHERE item_id = ?1"
        ))?
        .query_row([item_id], read_carried)
        .optional()?)
}

pub fn identity_owners(conn: &Connection) -> Result<HashMap<String, String>, CoreError> {
    let mut statement = conn.prepare(
        "SELECT identity, item_id FROM folder_files WHERE identity IS NOT NULL
         UNION ALL SELECT identity, item_id FROM folder_carried WHERE identity IS NOT NULL",
    )?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn is_carried(conn: &Connection, item_id: &str) -> Result<bool, CoreError> {
    Ok(conn
        .prepare_cached("SELECT 1 FROM folder_carried WHERE item_id = ?1")?
        .exists([item_id])?)
}

/// Whether a file here is the item's: one the folder sends, one it misses, or one that carries it.
pub fn item_in_folder(conn: &Connection, item_id: &str) -> Result<bool, CoreError> {
    Ok(conn
        .prepare_cached(
            "SELECT 1 FROM folder_files WHERE item_id = ?1
             UNION ALL SELECT 1 FROM folder_carried WHERE item_id = ?1",
        )?
        .exists([item_id])?)
}

/// Moves the item's binding to a record of the file that carries it. `None` where a write or a removal at one of its paths is not settled, which needs the binding.
/// An item bound at several paths, none of them its file's, keeps the binding of the file's identity, else the one last seen.
pub(crate) fn carry(
    conn: &Connection,
    item_id: &str,
    carrier: &str,
    identity: Option<&str>,
) -> Result<Option<Carried>, CoreError> {
    let tx = conn.unchecked_transaction()?;
    let mut bound = bound_where(&tx, "WHERE item_id = ?1", [item_id])?;
    for row in &bound {
        if row.writes.landing.is_some() || taken_at(&tx, &row.path)?.is_some() {
            return Ok(None);
        }
    }
    let last: Option<String> = tx
        .query_row_cached(
            "SELECT path FROM folder_files WHERE item_id = ?1 ORDER BY seen_at DESC, path LIMIT 1",
            [item_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(at) = bound
        .iter()
        .position(|row| identity.is_some() && row.identity.as_deref() == identity)
        .or_else(|| {
            bound
                .iter()
                .position(|row| Some(&row.path) == last.as_ref())
        })
    else {
        return Ok(None);
    };
    for row in &bound {
        journal_clear(&tx, &row.path, item_id)?;
    }
    tx.execute_cached("DELETE FROM folder_files WHERE item_id = ?1", [item_id])?;
    let mut record = bound.swap_remove(at);
    let home = std::mem::replace(&mut record.path, carrier.to_string());
    if let Some(identity) = identity {
        record.identity = Some(identity.to_string());
    }
    let carried = Carried {
        home,
        since: crate::store::iso_at(crate::clock::system_time()),
        record,
    };
    tx.execute_cached(
        "INSERT INTO folder_carried (item_id, home, carrier, since, content_hash, links, edge_lines)
         VALUES (?1, ?2, ?3, ?4, '', '[]', '[]')",
        params![item_id, carried.home, carrier, carried.since],
    )?;
    keep_carried(&tx, &carried.record)?;
    tx.commit()?;
    Ok(Some(carried))
}

pub(crate) fn follow_carrier(
    conn: &Connection,
    carried: &Carried,
    carrier: &str,
    identity: Option<&str>,
) -> Result<Carried, CoreError> {
    let mut now = carried.clone();
    now.record.path = carrier.to_string();
    if let Some(identity) = identity {
        now.record.identity = Some(identity.to_string());
    }
    if now != *carried {
        conn.execute_cached(
            "UPDATE folder_carried SET carrier = ?2, identity = ?3 WHERE item_id = ?1",
            params![now.item_id(), now.carrier(), now.record.identity],
        )?;
    }
    Ok(now)
}

// Everything of the record but where its file is.
fn keep_carried(conn: &Connection, record: &Bound) -> Result<(), CoreError> {
    conn.execute_cached(
        "UPDATE folder_carried SET
           identity = ?2, content_hash = ?3, written_hash = ?4, links = ?5, edge_lines = ?6,
           edit_line = ?7, writes = ?8, presentation = ?9, blob = ?10, embeds = ?11, bases = ?12,
           hold = ?13, hold_detail = ?14, volume = ?15
         WHERE item_id = ?1",
        params![
            record.item_id,
            record.identity,
            record.content_hash,
            record.written_hash,
            serde_json::to_string(&record.links)?,
            serde_json::to_string(&record.lines)?,
            record.edit_line,
            serde_json::to_string(&record.writes)?,
            record
                .presentation
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
            record.blob,
            serde_json::to_string(&record.embeds)?,
            bases_column(&record.bases),
            record.held.as_ref().map(super::Hold::kind),
            record.held.as_ref().and_then(super::Hold::detail),
            volume_column(&record.volume)?
        ],
    )?;
    Ok(())
}

pub(crate) fn end_carried(conn: &Connection, item_id: &str) -> Result<(), CoreError> {
    if conn.execute_cached("DELETE FROM folder_carried WHERE item_id = ?1", [item_id])? > 0 {
        unpin_if_unheld(conn, item_id)?;
    }
    Ok(())
}

/// Moves a record to the id the server answered its create with, before the bindings move. An item the folder holds by that id already keeps the file it has.
pub(crate) fn adopt_record(
    conn: &Connection,
    local: &str,
    answered: &str,
) -> Result<(), CoreError> {
    let ended = if is_carried(conn, local)? {
        item_in_folder(conn, answered)?.then_some(local)
    } else {
        bound_to_item(conn, local)?.map(|_| answered)
    };
    if let Some(ended) = ended {
        conn.execute_cached("DELETE FROM folder_carried WHERE item_id = ?1", [ended])?;
    }
    conn.execute_cached(
        "UPDATE folder_carried SET item_id = ?2 WHERE item_id = ?1",
        [local, answered],
    )?;
    Ok(())
}

/// Whether any file is recorded otherwise than on the folder's own volume.
pub(crate) fn any_volume(conn: &Connection) -> Result<bool, CoreError> {
    Ok(conn.query_row_cached(
        "SELECT EXISTS (SELECT 1 FROM folder_files WHERE volume IS NOT NULL)
             OR EXISTS (SELECT 1 FROM folder_carried WHERE volume IS NOT NULL)",
        [],
        |row| row.get(0),
    )?)
}

/// The volume recorded for a binding's file or, with `carried`, for the file that carries an item.
pub(crate) struct FileVolume {
    pub(crate) path: String,
    item_id: String,
    pub(crate) volume: Volume,
    carried: bool,
}

impl FileVolume {
    pub(crate) fn of(bound: &Bound) -> FileVolume {
        FileVolume {
            path: bound.path.clone(),
            item_id: bound.item_id.clone(),
            volume: bound.volume.clone(),
            carried: false,
        }
    }
}

pub(crate) fn file_volumes(conn: &Connection) -> Result<Vec<FileVolume>, CoreError> {
    let mut statement = conn.prepare(
        "SELECT path, item_id, volume, 0 FROM folder_files
         UNION ALL SELECT carrier, item_id, volume, 1 FROM folder_carried",
    )?;
    let rows = statement.query_map([], |row| {
        let path: String = row.get(0)?;
        Ok(FileVolume {
            item_id: row.get(1)?,
            volume: read_volume(row, 2, &path)?,
            carried: row.get(3)?,
            path,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn set_volume(
    conn: &Connection,
    file: &FileVolume,
    volume: &Volume,
) -> Result<(), CoreError> {
    let sql = if file.carried {
        "UPDATE folder_carried SET volume = ?3 WHERE carrier = ?1 AND item_id = ?2"
    } else {
        "UPDATE folder_files SET volume = ?3 WHERE path = ?1 AND item_id = ?2"
    };
    conn.execute_cached(
        sql,
        params![file.path, file.item_id, volume_column(volume)?],
    )?;
    Ok(())
}

/// The item's file is gone under every name: it is missing at the path it was bound at, its grace starting now. `volume` is the one that path is on, which need not be the one the file was on.
pub(crate) fn release_home(
    conn: &Connection,
    carried: &Carried,
    volume: Volume,
) -> Result<(), CoreError> {
    let bound = Bound {
        volume,
        ..carried.at(&carried.home)
    };
    bind(conn, &bound)?;
    journal_clear(conn, &carried.home, carried.item_id())?;
    journal_missing(conn, &carried.home, carried.item_id())
}

/// The item's file is gone under every name and another file has its path: the person settles it.
pub(crate) fn release_unsure(
    conn: &Connection,
    carried: &Carried,
    reason: &str,
) -> Result<(), CoreError> {
    end_carried(conn, carried.item_id())?;
    hold_carried(conn, carried, &carried.home, Unsure::why(reason))
}

/// Holds the delete of a carried item at `path`, which no binding names.
pub(crate) fn hold_carried(
    conn: &Connection,
    carried: &Carried,
    path: &str,
    unsure: Unsure,
) -> Result<(), CoreError> {
    let item_id = carried.item_id();
    conn.execute_cached(
        "INSERT INTO folder_journal (path, item_id, missing_since, identity, content_hash)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (path, item_id) DO UPDATE SET
           missing_since = excluded.missing_since, identity = excluded.identity,
           content_hash = excluded.content_hash",
        params![
            path,
            item_id,
            crate::store::iso_at(crate::clock::system_time()),
            carried.record.identity,
            carried.record.content_hash
        ],
    )?;
    journal_keep(conn, path, item_id, Some(&Kept::Unsure(unsure)))
}

/// What the folder records of an item, at whichever file is the item's: read and kept by item, never by path.
#[derive(Debug, Clone, PartialEq)]
pub struct ItemRecord {
    pub bound: Bound,
    home: Option<String>,
}

impl ItemRecord {
    /// The path whose name and directory the item's file was written for.
    pub fn written_at(&self) -> &str {
        self.home.as_deref().unwrap_or(&self.bound.path)
    }

    pub fn keep(&self, conn: &Connection) -> Result<(), CoreError> {
        if self.home.is_some() {
            keep_carried(conn, &self.bound)
        } else {
            bind(conn, &self.bound)
        }
    }

    /// Keeps the writes alone, and binds nothing.
    pub(crate) fn keep_writes(&self, conn: &Connection) -> Result<(), CoreError> {
        let writes = serde_json::to_string(&self.bound.writes)?;
        let (sql, key) = if self.home.is_some() {
            (
                "UPDATE folder_carried SET writes = ?2 WHERE item_id = ?1",
                &self.bound.item_id,
            )
        } else {
            (
                "UPDATE folder_files SET writes = ?2 WHERE path = ?1",
                &self.bound.path,
            )
        };
        conn.execute_cached(sql, params![key, writes])?;
        Ok(())
    }
}

fn records_where<P: rusqlite::Params + Copy>(
    conn: &Connection,
    clause: &str,
    params: P,
) -> Result<Vec<ItemRecord>, CoreError> {
    let mut records: Vec<ItemRecord> = bound_where(conn, clause, params)?
        .into_iter()
        .map(|bound| ItemRecord { bound, home: None })
        .collect();
    let mut statement = conn.prepare(&format!(
        "SELECT {CARRIED_COLUMNS} FROM folder_carried {clause} ORDER BY item_id"
    ))?;
    for carried in statement.query_map(params, read_carried)? {
        let Carried { home, record, .. } = carried?;
        records.push(ItemRecord {
            bound: record,
            home: Some(home),
        });
    }
    Ok(records)
}

pub fn records_of(conn: &Connection, item_id: &str) -> Result<Vec<ItemRecord>, CoreError> {
    records_where(conn, "WHERE item_id = ?1", [item_id])
}

pub fn records_with_identity(conn: &Connection, identity: &str) -> Result<Vec<Bound>, CoreError> {
    Ok(bounds(records_where(
        conn,
        "WHERE identity = ?1",
        [identity],
    )?))
}

pub fn records_with_hash(conn: &Connection, content_hash: &str) -> Result<Vec<Bound>, CoreError> {
    Ok(bounds(records_where(
        conn,
        "WHERE content_hash = ?1",
        [content_hash],
    )?))
}

pub fn every_record(conn: &Connection) -> Result<Vec<Bound>, CoreError> {
    Ok(bounds(records_where(conn, "", [])?))
}

fn bounds(records: Vec<ItemRecord>) -> Vec<Bound> {
    records.into_iter().map(|record| record.bound).collect()
}

pub fn bound_at(conn: &Connection, path: &str) -> Result<Option<Bound>, CoreError> {
    Ok(conn
        .query_row(
            &format!("SELECT {BOUND_COLUMNS} FROM folder_files WHERE path = ?1"),
            [path],
            read_bound,
        )
        .optional()?)
}

/// When the binding at `path` was last written.
pub(crate) fn seen_at(conn: &Connection, path: &str) -> Result<Option<String>, CoreError> {
    Ok(conn
        .query_row_cached(
            "SELECT seen_at FROM folder_files WHERE path = ?1",
            [path],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn any_held_or_refused(conn: &Connection) -> Result<bool, CoreError> {
    Ok(conn.query_row_cached(
        "SELECT EXISTS (SELECT 1 FROM folder_files WHERE hold IS NOT NULL
           OR (json_valid(writes) AND json_array_length(writes, '$.refused') > 0))",
        [],
        |row| row.get(0),
    )?)
}

pub fn bound_to_item(conn: &Connection, item_id: &str) -> Result<Option<Bound>, CoreError> {
    Ok(conn
        .query_row(
            &format!("SELECT {BOUND_COLUMNS} FROM folder_files WHERE item_id = ?1"),
            [item_id],
            read_bound,
        )
        .optional()?)
}

pub fn bound_beside(conn: &Connection, item_id: &str, path: &str) -> Result<bool, CoreError> {
    Ok(conn.query_row_cached(
        "SELECT EXISTS (SELECT 1 FROM folder_files WHERE item_id = ?1 AND path <> ?2)",
        [item_id, path],
        |row| row.get(0),
    )?)
}

pub fn bound_paths(conn: &Connection) -> Result<Vec<(String, String)>, CoreError> {
    let mut statement = conn.prepare("SELECT path, item_id FROM folder_files ORDER BY path")?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn every_bound(conn: &Connection) -> Result<Vec<Bound>, CoreError> {
    bound_where(conn, "", [])
}

// Every item record that can be read, at the path its file was written for, and the item of each one that cannot.
pub(crate) fn every_record_readable(
    conn: &Connection,
) -> Result<(Vec<Bound>, Vec<String>), CoreError> {
    let carried = BOUND_COLUMNS.replacen("path", "home", 1);
    let mut statement = conn.prepare(&format!(
        "SELECT {BOUND_COLUMNS} FROM folder_files
         UNION ALL SELECT {carried} FROM folder_carried"
    ))?;
    let mut rows = statement.query([])?;
    let (mut readable, mut unreadable) = (Vec::new(), Vec::new());
    while let Some(row) = rows.next()? {
        match read_bound(row) {
            Ok(bound) => readable.push(bound),
            Err(_) => unreadable.push(row.get(1)?),
        }
    }
    Ok((readable, unreadable))
}

pub fn bound_landing(conn: &Connection) -> Result<Vec<Bound>, CoreError> {
    bound_where(
        conn,
        "WHERE NOT json_valid(writes) OR json_type(writes) <> 'object'
           OR json_type(writes, '$.landing') <> 'null'",
        [],
    )
}

pub fn bound_held_or_refused(conn: &Connection) -> Result<Vec<Bound>, CoreError> {
    bound_where(
        conn,
        "WHERE hold IS NOT NULL OR NOT json_valid(writes) OR json_type(writes) <> 'object'
           OR json_array_length(writes, '$.refused') > 0",
        [],
    )
}

/// Bindings held until the folder judges their file: `folder-files/unproven-held`.
pub fn bound_judging(conn: &Connection) -> Result<Vec<Bound>, CoreError> {
    bound_where(
        conn,
        "WHERE hold IN (?1, ?2)",
        params![
            super::Hold::BaseUnproven.kind(),
            super::Hold::BaseGone.kind()
        ],
    )
}

/// Bindings of files bound to a conflicted copy of the item they name.
pub fn bound_to_copies(conn: &Connection) -> Result<Vec<Bound>, CoreError> {
    bound_where(conn, COPIES, [])
}

pub fn records_of_copies(conn: &Connection) -> Result<Vec<Bound>, CoreError> {
    Ok(bounds(records_where(conn, COPIES, [])?))
}

const COPIES: &str = "WHERE json_valid(bases) AND json_type(bases, '$.copy_of') = 'text'";

pub fn bound_giving_beside(conn: &Connection) -> Result<Vec<Bound>, CoreError> {
    bound_where(conn, "WHERE instr(writes, '\"beside\"') > 0", [])
}

/// Bindings of copies whose placement is not yet shown: `folder-files/unproven-copy-placed-held`.
pub fn bound_placement_due(conn: &Connection) -> Result<Vec<Bound>, CoreError> {
    bound_where(
        conn,
        "WHERE json_valid(bases) AND json_extract(bases, '$.placement_due') = 1",
        [],
    )
}

pub fn records_refused(conn: &Connection) -> Result<Vec<ItemRecord>, CoreError> {
    records_where(
        conn,
        "WHERE json_valid(writes) AND json_array_length(writes, '$.refused') > 0",
        [],
    )
}

/// Takes a write the person discarded off each file's record. Call in the transaction that takes it out of the queue.
pub(crate) fn let_go_of_refused(conn: &Connection, write: &str) -> Result<(), CoreError> {
    for mut record in records_refused(conn)? {
        let refused = &mut record.bound.writes.refused;
        let before = refused.len();
        refused.retain(|refused| refused.write.as_deref() != Some(write));
        if refused.len() != before {
            record.keep_writes(conn)?;
        }
    }
    Ok(())
}

/// Has each file that holds the refusal of `write`, which was never sent, wait for its answer again. Call in the transaction that releases it.
pub(crate) fn wait_on_released(conn: &Connection, write: &str) -> Result<(), CoreError> {
    for mut record in records_refused(conn)? {
        let writes = &mut record.bound.writes;
        let Some(at) = writes
            .refused
            .iter()
            .position(|refused| refused.write.as_deref() == Some(write))
        else {
            continue;
        };
        let refused = writes.refused.remove(at);
        writes.queued.push(Queued {
            id: write.into(),
            save: refused.save,
            line: None,
            default: matches!(refused.change, Change::DefaultEdge { .. }),
        });
        record.keep_writes(conn)?;
    }
    Ok(())
}

pub fn bound_to_lost_items(conn: &Connection) -> Result<Vec<String>, CoreError> {
    let mut statement = conn.prepare(
        "SELECT path FROM folder_files WHERE item_id NOT IN (SELECT id FROM items) ORDER BY path",
    )?;
    let rows = statement.query_map([], |row| row.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn records_awaiting(conn: &Connection) -> Result<Vec<ItemRecord>, CoreError> {
    records_where(
        conn,
        "WHERE json_valid(writes) AND json_array_length(writes, '$.queued') > 0",
        [],
    )
}

/// Records with a send not yet answered, or a write queued from their file. The text test only skips rows that cannot match; the generations decide.
pub fn records_sending(conn: &Connection) -> Result<Vec<ItemRecord>, CoreError> {
    records_where(
        conn,
        "WHERE (instr(bases, '\"sent\"') > 0 AND json_valid(bases)
              AND EXISTS (SELECT 1 FROM json_each(bases, '$.held')
                          WHERE json_extract(value, '$.how.kind') = 'sent'))
           OR (json_valid(writes) AND json_array_length(writes, '$.queued') > 0)",
        [],
    )
}

/// The files that can show a field as a conflicted copy holds it.
pub fn records_in_copies(conn: &Connection) -> Result<Vec<ItemRecord>, CoreError> {
    records_where(conn, "WHERE instr(bases, '\"copy\":{') > 0", [])
}

pub fn bound_links_due(conn: &Connection) -> Result<Vec<Bound>, CoreError> {
    bound_where(conn, "WHERE instr(writes, '\"links_due\"') > 0", [])
}

pub fn records_unseeded(conn: &Connection) -> Result<Vec<ItemRecord>, CoreError> {
    records_where(conn, "WHERE bases IS NULL", [])
}

pub fn every_bound_to_item(conn: &Connection, item_id: &str) -> Result<Vec<Bound>, CoreError> {
    bound_where(conn, "WHERE item_id = ?1", [item_id])
}

#[derive(Debug, Clone, PartialEq)]
pub struct Binding {
    pub item_id: String,
    digest: u64,
}

pub fn bindings(conn: &Connection) -> Result<HashMap<String, Binding>, CoreError> {
    use rusqlite::types::ValueRef;
    use std::hash::Hasher;
    let mut statement = conn.prepare(&format!("SELECT {BOUND_COLUMNS} FROM folder_files"))?;
    let columns = statement.column_count();
    let mut rows = statement.query([])?;
    let mut found = HashMap::new();
    while let Some(row) = rows.next()? {
        let mut hasher = std::hash::DefaultHasher::new();
        for at in 0..columns {
            match row.get_ref(at)? {
                ValueRef::Null => hasher.write_u8(0),
                ValueRef::Integer(number) => hasher.write_i64(number),
                ValueRef::Real(number) => hasher.write_u64(number.to_bits()),
                ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
                    hasher.write_usize(bytes.len());
                    hasher.write(bytes);
                }
            }
        }
        found.insert(
            row.get(0)?,
            Binding {
                item_id: row.get(1)?,
                digest: hasher.finish(),
            },
        );
    }
    Ok(found)
}

pub fn item_ids(conn: &Connection) -> Result<std::collections::HashSet<String>, CoreError> {
    let mut statement = conn
        .prepare("SELECT item_id FROM folder_files UNION ALL SELECT item_id FROM folder_carried")?;
    let ids = statement.query_map([], |row| row.get(0))?;
    Ok(ids.collect::<rusqlite::Result<_>>()?)
}

fn bound_where<P: rusqlite::Params>(
    conn: &Connection,
    clause: &str,
    params: P,
) -> Result<Vec<Bound>, CoreError> {
    let mut statement = conn.prepare(&format!(
        "SELECT {BOUND_COLUMNS} FROM folder_files {clause} ORDER BY path",
    ))?;
    let rows = statement.query_map(params, read_bound)?;
    let mut bound = Vec::new();
    for row in rows {
        bound.push(row?);
    }
    Ok(bound)
}

fn read_bound(row: &rusqlite::Row<'_>) -> rusqlite::Result<Bound> {
    let links: String = row.get(5)?;
    let path: String = row.get(0)?;
    Ok(Bound {
        item_id: row.get(1)?,
        identity: row.get(2)?,
        volume: read_volume(row, 15, &path)?,
        content_hash: row.get(3)?,
        written_hash: row.get(4)?,
        presentation: row
            .get::<_, Option<String>>(9)?
            .and_then(|value| serde_json::from_str(&value).ok()),
        blob: row.get(10)?,
        // Unreadable, it names no links, so no edge is removed for it.
        links: serde_json::from_str(&links).unwrap_or_default(),
        embeds: row
            .get::<_, Option<String>>(11)?
            .and_then(|embeds| serde_json::from_str(&embeds).ok())
            .unwrap_or_default(),
        lines: recorded(row, 6, &path)?,
        edit_line: row.get(7)?,
        held: hold_of(row, 13, &path)?,
        writes: recorded(row, 8, &path)?,
        // Unreadable, the binding is seeded again from the copy.
        bases: row
            .get::<_, Option<String>>(12)?
            .and_then(|bases| serde_json::from_str(&bases).ok())
            .unwrap_or_default(),
        path,
    })
}

fn hold_of(
    row: &rusqlite::Row<'_>,
    at: usize,
    path: &str,
) -> rusqlite::Result<Option<super::Hold>> {
    let Some(kind) = row.get::<_, Option<String>>(at)? else {
        return Ok(None);
    };
    super::Hold::stored(&kind, row.get(at + 1)?)
        .map(Some)
        .ok_or_else(|| {
            rusqlite::Error::FromSqlConversionFailure(
                at,
                rusqlite::types::Type::Text,
                format!("why the folder holds {path} cannot be read: {kind}").into(),
            )
        })
}

fn volume_column(volume: &Volume) -> Result<Option<String>, CoreError> {
    Ok(match volume {
        Volume::Own => None,
        volume => Some(serde_json::to_string(volume)?),
    })
}

fn read_volume(row: &rusqlite::Row<'_>, at: usize, path: &str) -> rusqlite::Result<Volume> {
    let volume: Option<String> = row.get(at)?;
    volume.map_or(Ok(Volume::Own), |volume| read_as(&volume, at, path))
}

/// An unseeded record stays NULL, so the upgrade's seeding finds it.
pub(super) fn bases_column(bases: &super::bases::Bases) -> Option<String> {
    bases
        .seeded
        .then(|| serde_json::to_string(bases).ok())
        .flatten()
}

/// Read as empty, a record of lines would leave a taken-out line's edge on the server, and one of writes would drop a refusal.
fn recorded<T: serde::de::DeserializeOwned>(
    row: &rusqlite::Row<'_>,
    at: usize,
    path: &str,
) -> rusqlite::Result<T> {
    read_as(&row.get::<_, String>(at)?, at, path)
}

fn read_as<T: serde::de::DeserializeOwned>(
    text: &str,
    at: usize,
    path: &str,
) -> rusqlite::Result<T> {
    serde_json::from_str(text).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            at,
            rusqlite::types::Type::Text,
            format!("what the folder records of {path} cannot be read: {error}").into(),
        )
    })
}

/// A store another build made can lack the table of carried items.
pub(crate) fn keeps_carried(conn: &Connection) -> Result<bool, CoreError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM main.sqlite_master WHERE type = 'table' AND name = 'folder_carried')",
        [],
        |row| row.get(0),
    )?)
}

pub(crate) fn unreadable_record(conn: &Connection) -> Result<Option<String>, CoreError> {
    let tables = [("path", "folder_files")]
        .into_iter()
        .chain(keeps_carried(conn)?.then_some(("carrier", "folder_carried")));
    for (path, table) in tables {
        let mut statement = conn.prepare(&format!(
            "SELECT {path}, edge_lines, writes FROM main.{table}"
        ))?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let lines = serde_json::from_str::<Vec<Line>>(&row.get::<_, String>(1)?);
            let writes = serde_json::from_str::<Writes>(&row.get::<_, String>(2)?);
            if lines.is_err() || writes.is_err() {
                return Ok(Some(row.get(0)?));
            }
        }
    }
    Ok(None)
}

pub fn copy_moment(conn: &Connection) -> Result<String, CoreError> {
    let cursor = crate::store::meta_get(conn, crate::store::META_EVENT_CURSOR)?;
    let revision = crate::store::copy_revision(conn)?;
    Ok(format!("{}/{revision}", cursor.unwrap_or_default()))
}

/// `OR IGNORE` keeps the first sighting, so a folder scanning every second
/// still reaches the grace.
pub fn journal_missing(conn: &Connection, path: &str, item_id: &str) -> Result<(), CoreError> {
    conn.execute_cached(
        "INSERT OR IGNORE INTO folder_journal
           (path, item_id, missing_since, identity, content_hash)
         SELECT ?1, ?2, ?3, f.identity, f.content_hash
         FROM (SELECT 1) LEFT JOIN folder_files f ON f.path = ?1 AND f.item_id = ?2",
        params![
            path,
            item_id,
            crate::store::iso_at(crate::clock::system_time())
        ],
    )?;
    Ok(())
}

/// A row that outlives its question becomes a delete nobody asked for.
pub fn journal_clear(conn: &Connection, path: &str, item_id: &str) -> Result<(), CoreError> {
    conn.execute_cached(
        "DELETE FROM folder_journal WHERE path = ?1 AND item_id = ?2",
        [path, item_id],
    )?;
    Ok(())
}

/// Counts a held missing file as missing from now on.
pub(crate) fn journal_restart(
    conn: &Connection,
    path: &str,
    item_id: &str,
) -> Result<(), CoreError> {
    journal_keep(conn, path, item_id, None)?;
    conn.execute_cached(
        "UPDATE folder_journal SET missing_since = ?3 WHERE path = ?1 AND item_id = ?2",
        params![
            path,
            item_id,
            crate::store::iso_at(crate::clock::system_time())
        ],
    )?;
    Ok(())
}

/// Ends the holds of the item whose file was away.
pub(crate) fn journal_clear_away(conn: &Connection, item_id: &str) -> Result<(), CoreError> {
    conn.execute_cached(
        "DELETE FROM folder_journal WHERE item_id = ?1 AND kept = 'unsure' AND away IS NOT NULL",
        [item_id],
    )?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kept {
    Arriving,
    Unsure(Unsure),
}

impl Kept {
    pub fn away(&self) -> Option<&Unsure> {
        match self {
            Kept::Unsure(unsure) if unsure.away.is_some() => Some(unsure),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsure {
    pub reason: String,
    pub waits_on: Option<Vec<PathBuf>>,
    // A folder it waits on did not answer in time, so a later pass decides it again.
    pub unanswered: bool,
    /// Where the file is held because its place cannot be read.
    pub away: Option<Box<Away>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Away {
    /// The directory that is a link or that holds the link, or that the volume is mounted on.
    pub directory: String,
    /// Held for a link, and not for a volume alone.
    pub link: bool,
    /// The person keeps the item, and hears no more of it.
    pub kept: bool,
    /// The volume the file was last read on.
    pub read: Volume,
}

impl Unsure {
    pub fn why(reason: impl Into<String>) -> Unsure {
        Unsure {
            reason: reason.into(),
            waits_on: Some(Vec::new()),
            unanswered: false,
            away: None,
        }
    }

    pub fn on(reason: impl Into<String>, waits_on: Vec<PathBuf>) -> Unsure {
        Unsure {
            reason: reason.into(),
            waits_on: Some(waits_on),
            unanswered: false,
            away: None,
        }
    }

    pub fn linked(&self) -> bool {
        self.away.as_ref().is_some_and(|away| away.link)
    }

    /// Where the file is held, unless the person keeps it and so hears no more of it.
    pub fn said(&self) -> Option<&Away> {
        self.away.as_deref().filter(|away| !away.kept)
    }

    pub fn waits_on(&self, dir: &Path) -> bool {
        self.waits_on
            .as_ref()
            .is_some_and(|dirs| dirs.iter().any(|waited| waited == dir))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Journaled {
    pub path: String,
    pub item_id: String,
    pub missing_since: String,
    pub kept: Option<Kept>,
    pub identity: Option<String>,
    pub content_hash: Option<String>,
}

impl Journaled {
    pub fn looked_for(&self) -> bool {
        matches!(
            self.kept,
            Some(
                Kept::Arriving
                    | Kept::Unsure(Unsure {
                        unanswered: true,
                        ..
                    })
            )
        )
    }

    pub fn held(&self) -> bool {
        matches!(self.kept, Some(Kept::Unsure(_)))
    }

    /// Whether another folder has the file and has not taken it yet.
    pub fn arriving(&self) -> bool {
        self.kept == Some(Kept::Arriving)
    }

    pub fn away(&self) -> Option<&Unsure> {
        self.kept.as_ref().and_then(Kept::away)
    }
}

// The create of the copy `bound` names, while this queue holds it unanswered.
pub(super) fn copy_asked(
    conn: &Connection,
    bound: &Bound,
) -> Result<Option<super::bases::Generation>, CoreError> {
    if bound.bases.copy_of.is_none() {
        return Ok(None);
    }
    // An edit queued before the copy was answered is sent on version 0 too, so the create is told apart by its row.
    for generation in bound
        .bases
        .held
        .iter()
        .filter(|generation| generation.is_sent())
    {
        let Some(write) = generation.write() else {
            continue;
        };
        if let Some(queued) = crate::store::queued_write(conn, write)?
            && queued.kind == WriteKind::CreateItem
        {
            // An answered row stays in the queue until it is cleared.
            return Ok(unsent(&queued).then(|| generation.clone()));
        }
    }
    Ok(None)
}

pub fn journal_keep(
    conn: &Connection,
    path: &str,
    item_id: &str,
    kept: Option<&Kept>,
) -> Result<(), CoreError> {
    let (kind, reason, waits_on, unanswered, away) = match kept {
        Some(Kept::Arriving) => (Some("arriving"), None, None, false, None),
        Some(Kept::Unsure(unsure)) => (
            Some("unsure"),
            Some(unsure.reason.as_str()),
            unsure
                .waits_on
                .as_ref()
                .map(serde_json::to_string)
                .transpose()
                .map_err(|error| CoreError::Store(error.to_string()))?,
            unsure.unanswered,
            unsure
                .away
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
        ),
        None => (None, None, None, false, None),
    };
    conn.execute_cached(
        "UPDATE folder_journal SET kept = ?3, reason = ?4, waits_on = ?5, unanswered = ?6, away = ?7
         WHERE path = ?1 AND item_id = ?2",
        params![path, item_id, kind, reason, waits_on, unanswered, away],
    )?;
    Ok(())
}

pub fn items_binned_or_gone_while_missing(
    conn: &Connection,
) -> Result<std::collections::HashSet<String>, CoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT item_id FROM folder_journal WHERE NOT EXISTS
           (SELECT 1 FROM items WHERE items.id = item_id AND items.state != 'trashed')",
    )?;
    let rows = statement.query_map([], |row| row.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn journaled_at(
    conn: &Connection,
    path: &str,
    item_id: &str,
) -> Result<Option<Journaled>, CoreError> {
    Ok(conn
        .prepare_cached(&format!(
            "SELECT {JOURNALED} FROM folder_journal WHERE path = ?1 AND item_id = ?2"
        ))?
        .query_row([path, item_id], journaled_row)
        .optional()?)
}

/// Whether the deletion of the item's file is on hold, at a place that can be read.
pub fn gone_on_hold(conn: &Connection, path: &str, item_id: &str) -> Result<bool, CoreError> {
    let gone = journaled_at(conn, path, item_id)?;
    Ok(gone.is_some_and(|gone| gone.held() && gone.away().is_none()))
}

const JOURNALED: &str = "path, item_id, missing_since, kept, reason, identity, content_hash, waits_on, unanswered, away";

fn journaled_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Journaled> {
    let reason: Option<String> = row.get(4)?;
    let path: String = row.get(0)?;
    Ok(Journaled {
        item_id: row.get(1)?,
        missing_since: row.get(2)?,
        kept: match row.get::<_, Option<String>>(3)?.as_deref() {
            Some("arriving") => Some(Kept::Arriving),
            Some(_) => Some(Kept::Unsure(Unsure {
                reason: reason.unwrap_or_default(),
                // Unreadable, it waits on nothing a forget can name.
                waits_on: row
                    .get::<_, Option<String>>(7)?
                    .map(|json| serde_json::from_str(&json).unwrap_or_default()),
                unanswered: row.get(8)?,
                away: row
                    .get::<_, Option<String>>(9)?
                    .map(|away| read_as(&away, 9, &path))
                    .transpose()?,
            })),
            None => None,
        },
        identity: row.get(5)?,
        content_hash: row.get(6)?,
        path,
    })
}

pub fn journaled(conn: &Connection) -> Result<Vec<Journaled>, CoreError> {
    let mut statement = conn.prepare(&format!(
        "SELECT {JOURNALED} FROM folder_journal ORDER BY path, item_id"
    ))?;
    let rows = statement.query_map([], journaled_row)?;
    let mut journaled = Vec::new();
    for row in rows {
        journaled.push(row?);
    }
    Ok(journaled)
}

/// Leaves out each binding's `seen_at` and the folder's health and rate-limit wait, which a pass writes whatever it finds.
pub fn record_digest(conn: &Connection) -> Result<[u8; 32], CoreError> {
    use rusqlite::types::ValueRef;
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    let mut take = |sql: &str, params: &[&dyn rusqlite::ToSql]| -> Result<(), CoreError> {
        let mut statement = conn.prepare(sql)?;
        let columns = statement.column_count();
        let mut rows = statement.query(params)?;
        while let Some(row) = rows.next()? {
            for column in 0..columns {
                // Tagged and length-prefixed, so no two rows read as one.
                let (tag, bytes): (u8, Vec<u8>) = match row.get_ref(column)? {
                    ValueRef::Null => (0, Vec::new()),
                    ValueRef::Integer(value) => (1, value.to_le_bytes().to_vec()),
                    ValueRef::Real(value) => (2, value.to_le_bytes().to_vec()),
                    ValueRef::Text(value) => (3, value.to_vec()),
                    ValueRef::Blob(value) => (4, value.to_vec()),
                };
                digest.update([tag]);
                digest.update((bytes.len() as u64).to_le_bytes());
                digest.update(&bytes);
            }
        }
        digest.update([0xff]);
        Ok(())
    };
    take(
        "SELECT path, item_id, identity, content_hash, presentation, blob, written_hash, links, edge_lines, edit_line, writes, bases, hold, hold_detail, volume FROM folder_files ORDER BY path",
        &[],
    )?;
    take(
        &format!("SELECT {CARRIED_COLUMNS} FROM folder_carried ORDER BY item_id"),
        &[],
    )?;
    take(
        &format!("SELECT {JOURNALED} FROM folder_journal ORDER BY path, item_id"),
        &[],
    )?;
    take(
        "SELECT key, value FROM meta WHERE key >= ?1 AND key < ?2 AND key NOT IN (?3, ?4, ?5) ORDER BY key",
        &[
            &"folder_",
            &crate::store::prefix_end("folder_"),
            &super::health::META,
            &super::watch::SEND_AGAIN_AT,
            &super::heard::META_UNAVAILABLE,
        ],
    )?;
    Ok(digest.finalize().into())
}

pub fn bound_count(conn: &Connection) -> Result<usize, CoreError> {
    let count: i64 =
        conn.query_row_cached("SELECT COUNT(*) FROM folder_files", [], |row| row.get(0))?;
    Ok(usize::try_from(count).unwrap_or(0))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Removal {
    Disk,
    Pull,
}

impl Removal {
    fn key(self) -> &'static str {
        match self {
            Removal::Disk => "folder_paused_disk",
            Removal::Pull => "folder_paused_pull",
        }
    }

    fn undecided_key(self) -> &'static str {
        match self {
            Removal::Disk => "folder_undecided_disk",
            Removal::Pull => "folder_undecided_pull",
        }
    }
}

/// The files whose removal waits for the person's answer.
pub fn unanswered(conn: &Connection, removal: Removal) -> Result<Vec<String>, CoreError> {
    list(conn, removal.key())
}

pub fn list(conn: &Connection, key: &str) -> Result<Vec<String>, CoreError> {
    Ok(crate::store::meta_get(conn, key)?
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default())
}

const PAUSED_ADDITIONS: &str = "folder_paused_add";

pub fn paused_additions(conn: &Connection) -> Result<Vec<String>, CoreError> {
    list(conn, PAUSED_ADDITIONS)
}

pub fn set_paused_additions(conn: &Connection, paths: &[String]) -> Result<(), CoreError> {
    set_list(conn, PAUSED_ADDITIONS, paths)
}

const REMOVAL_WAITS: &str = "folder_removal_waits";

/// Files left waiting because a trash or a purge held what their writes name.
pub fn removal_waits(conn: &Connection) -> Result<Vec<String>, CoreError> {
    list(conn, REMOVAL_WAITS)
}

pub fn set_removal_waits(conn: &Connection, paths: &[String]) -> Result<(), CoreError> {
    set_list(conn, REMOVAL_WAITS, paths)
}

pub fn add_removal_wait(conn: &Connection, path: &str) -> Result<(), CoreError> {
    let mut waits = removal_waits(conn)?;
    if !waits.iter().any(|wait| wait == path) {
        waits.push(path.to_string());
        waits.sort();
        set_removal_waits(conn, &waits)?;
    }
    Ok(())
}

pub const REMOVED_FOLDERS: &str = "folder_others_removed";

const HELD_OUTSIDE: &str = "folder_held_outside";

pub fn held_outside(conn: &Connection) -> Result<Vec<String>, CoreError> {
    list(conn, HELD_OUTSIDE)
}

pub fn set_held_outside(conn: &Connection, paths: &[String]) -> Result<(), CoreError> {
    set_list(conn, HELD_OUTSIDE, paths)
}

const PAUSED_BASE: &str = "folder_paused_add_base";

pub fn paused_base(conn: &Connection) -> Result<usize, CoreError> {
    Ok(crate::store::meta_get(conn, PAUSED_BASE)?
        .and_then(|text| text.parse().ok())
        .unwrap_or_default())
}

pub fn set_paused_base(conn: &Connection, base: usize) -> Result<(), CoreError> {
    if crate::store::meta_get(conn, PAUSED_BASE)?.as_deref() == Some(base.to_string().as_str()) {
        return Ok(());
    }
    crate::store::meta_set(conn, PAUSED_BASE, &base.to_string())
}

pub fn clear_paused_base(conn: &Connection) -> Result<(), CoreError> {
    crate::store::meta_delete(conn, PAUSED_BASE)
}

const ADDITIONS_SENT: &str = "folder_additions_sent";

pub const ADDITIONS_WINDOW_MS: i64 = 10 * 60_000;

pub fn additions_sent(conn: &Connection) -> Result<Vec<(i64, usize)>, CoreError> {
    Ok(crate::store::meta_get(conn, ADDITIONS_SENT)?
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default())
}

pub fn within_window(sent: &mut Vec<(i64, usize)>, now_ms: i64) -> usize {
    let now_minute = now_ms.div_euclid(60_000);
    sent.retain(|(minute, _)| {
        *minute <= now_minute && (minute + 1) * 60_000 > now_ms - ADDITIONS_WINDOW_MS
    });
    sent.iter().map(|(_, count)| count).sum()
}

pub fn record_sent(sent: &mut Vec<(i64, usize)>, now_ms: i64, count: usize) {
    let minute = now_ms.div_euclid(60_000);
    match sent.iter_mut().find(|(at, _)| *at == minute) {
        Some((_, total)) => *total += count,
        None => sent.push((minute, count)),
    }
}

pub fn set_additions_sent(conn: &Connection, sent: &[(i64, usize)]) -> Result<(), CoreError> {
    if sent.is_empty() {
        return crate::store::meta_delete(conn, ADDITIONS_SENT);
    }
    let json = serde_json::to_string(sent)?;
    if crate::store::meta_get(conn, ADDITIONS_SENT)?.as_deref() == Some(json.as_str()) {
        return Ok(());
    }
    crate::store::meta_set(conn, ADDITIONS_SENT, &json)
}

const ADDITIONS_ALLOWED: &str = "folder_additions_allowed";

pub fn additions_allowed(conn: &Connection) -> Result<Vec<String>, CoreError> {
    list(conn, ADDITIONS_ALLOWED)
}

pub fn set_additions_allowed(conn: &Connection, paths: &[String]) -> Result<(), CoreError> {
    set_list(conn, ADDITIONS_ALLOWED, paths)
}

const ADDITIONS_GATED: &str = "folder_additions_gated";

pub fn additions_gated(conn: &Connection) -> Result<bool, CoreError> {
    Ok(crate::store::meta_get(conn, ADDITIONS_GATED)?.is_some() || bound_count(conn)? > 0)
}

pub fn gate_additions(conn: &Connection) -> Result<(), CoreError> {
    if crate::store::meta_get(conn, ADDITIONS_GATED)?.is_none() {
        crate::store::meta_set(conn, ADDITIONS_GATED, "1")?;
    }
    Ok(())
}

pub fn stat_of(conn: &Connection, path: &str) -> Result<Option<String>, CoreError> {
    Ok(conn
        .query_row_cached(
            "SELECT stat FROM folder_stats WHERE path = ?1",
            [path],
            |row| row.get(0),
        )
        .optional()?)
}

pub(crate) fn forget_stat(conn: &Connection, path: &str) -> Result<(), CoreError> {
    conn.execute_cached("DELETE FROM folder_stats WHERE path = ?1", [path])?;
    Ok(())
}

pub fn set_stats(
    conn: &Connection,
    stats: &[(String, String)],
    whole: bool,
) -> Result<(), CoreError> {
    let tx = conn.unchecked_transaction()?;
    if whole {
        tx.execute_cached("DELETE FROM folder_stats", [])?;
    }
    for (path, stat) in stats {
        tx.execute_cached(
            "INSERT INTO folder_stats (path, stat) VALUES (?1, ?2)
             ON CONFLICT (path) DO UPDATE SET stat = excluded.stat",
            [path, stat],
        )?;
    }
    tx.commit()?;
    Ok(())
}

pub fn unheld(conn: &Connection) -> Result<HashMap<String, (String, String)>, CoreError> {
    let mut statement =
        conn.prepare_cached("SELECT path, item_id, content_hash FROM folder_unheld")?;
    let rows = statement
        .query_map([], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?))))?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

pub fn set_unheld(
    conn: &Connection,
    known: &HashMap<String, (String, String)>,
    read: &[&str],
    answered: &HashMap<&str, (&str, &str)>,
) -> Result<(), CoreError> {
    let tx = conn.unchecked_transaction()?;
    for path in read {
        let was = known
            .get(*path)
            .map(|(item_id, hash)| (item_id.as_str(), hash.as_str()));
        match answered.get(path) {
            Some(&now) if was != Some(now) => {
                tx.execute_cached(
                    "INSERT INTO folder_unheld (path, item_id, content_hash) VALUES (?1, ?2, ?3)
                     ON CONFLICT (path) DO UPDATE SET
                       item_id = excluded.item_id, content_hash = excluded.content_hash",
                    [path, now.0, now.1],
                )?;
            }
            None if was.is_some() => {
                tx.execute_cached("DELETE FROM folder_unheld WHERE path = ?1", [path])?;
            }
            _ => {}
        }
    }
    tx.commit()?;
    Ok(())
}

pub fn prune_unheld(
    conn: &Connection,
    found: &std::collections::HashSet<String>,
) -> Result<(), CoreError> {
    for path in unheld(conn)?.into_keys() {
        if !found.contains(&path) {
            conn.execute_cached("DELETE FROM folder_unheld WHERE path = ?1", [path])?;
        }
    }
    Ok(())
}

/// The unanswered files, and those a confirm could not decide.
pub fn paused(conn: &Connection, removal: Removal) -> Result<Vec<String>, CoreError> {
    let mut paths = unanswered(conn, removal)?;
    paths.extend(list(conn, removal.undecided_key())?);
    paths.sort_unstable();
    paths.dedup();
    Ok(paths)
}

pub fn set_paused(conn: &Connection, removal: Removal, paths: &[String]) -> Result<(), CoreError> {
    set_list(conn, removal.key(), paths)?;
    set_list(conn, removal.undecided_key(), &[])
}

/// folder-guards/confirm-left-judged-anew
pub fn set_undecided(
    conn: &Connection,
    removal: Removal,
    paths: &[String],
) -> Result<(), CoreError> {
    set_list(conn, removal.undecided_key(), paths)?;
    set_list(conn, removal.key(), &[])
}

/// Written only where it changed, since a watch sets it on every pass.
pub fn set_list(conn: &Connection, key: &str, list: &[String]) -> Result<(), CoreError> {
    if self::list(conn, key)? == list {
        return Ok(());
    }
    if list.is_empty() {
        return crate::store::meta_delete(conn, key);
    }
    crate::store::meta_set(conn, key, &serde_json::to_string(list)?)
}

const UNMATCHED: &str = "folder_unmatched";

pub fn unmatched(conn: &Connection) -> Result<Vec<String>, CoreError> {
    list(conn, UNMATCHED)
}

pub fn set_unmatched(conn: &Connection, ids: &[String]) -> Result<(), CoreError> {
    set_list(conn, UNMATCHED, ids)
}

const OUTSIDE_STATE: &str = "folder_new_outside_state";

pub fn new_outside_state(conn: &Connection) -> Result<Vec<String>, CoreError> {
    list(conn, OUTSIDE_STATE)
}

pub fn set_new_outside_state(conn: &Connection, ids: &[String]) -> Result<(), CoreError> {
    set_list(conn, OUTSIDE_STATE, ids)
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use super::{BOUND_COLUMNS, bindings, prune_unheld, set_unheld, unheld};

    #[test]
    fn keeps_where_a_file_left_only_while_an_unsent_write_moves_or_deletes_it() {
        use crate::model::WriteKind;
        let core = crate::Core::open_in_memory(None).unwrap();
        let conn = core.conn().unwrap();
        let queue = |kind: WriteKind, item: &str, payload: &str| {
            let edge = matches!(kind, WriteKind::UpdateEdge);
            crate::store::enqueue(
                &conn,
                &crate::store::NewWrite {
                    kind,
                    item_id: Some(item),
                    to_id: edge.then_some("folder"),
                    edge_id: edge.then_some("placement"),
                    namespace: None,
                    tag: None,
                    blob: None,
                    base_version: Some(1),
                    payload,
                    depends_on: &[],
                },
            )
            .unwrap()
        };
        let moved = r#"{"properties":{"path":"next.md"}}"#;
        let answer = |verdict: &str| {
            conn.execute("UPDATE queue SET verdict = ?1", [verdict])
                .unwrap();
        };
        let note = |item: &str, path: &str| super::note_left(&conn, "folder", item, path).unwrap();
        let left = |item: &str| super::left_at(&conn).unwrap().get(item).cloned();

        note("a", "first.md");
        queue(WriteKind::UpdateEdge, "a", moved);
        note("a", "second.md");
        assert_eq!(left("a").as_deref(), Some("first.md"));
        note("b", "other.md");
        assert_eq!(left("a").as_deref(), Some("first.md"));

        answer("accepted");
        queue(WriteKind::UpdateItem, "a", "{}");
        note("a", "second.md");
        assert_eq!(left("a").as_deref(), Some("second.md"));
        assert_eq!(left("b"), None);

        queue(WriteKind::DeleteItem, "a", "{}");
        note("a", "third.md");
        assert_eq!(left("a").as_deref(), Some("second.md"));

        answer("dead");
        queue(WriteKind::UpdateEdge, "a", r#"{"properties":{"form":{}}}"#);
        note("a", "fourth.md");
        assert_eq!(left("a").as_deref(), Some("fourth.md"));
    }

    #[test]
    fn keeps_an_unheld_answer_until_its_file_changes_is_bound_or_goes() {
        let conn = crate::store::open_in_memory().unwrap();
        let answered = HashMap::from([("a.md", ("one", "h1")), ("b.md", ("two", "h2"))]);
        set_unheld(&conn, &HashMap::new(), &["a.md", "b.md", "c.md"], &answered).unwrap();
        let known = unheld(&conn).unwrap();
        assert_eq!(known.len(), 2);

        let answered = HashMap::from([("a.md", ("one", "h3"))]);
        set_unheld(&conn, &known, &["a.md", "b.md"], &answered).unwrap();
        assert_eq!(
            unheld(&conn).unwrap(),
            HashMap::from([("a.md".to_string(), ("one".to_string(), "h3".to_string()))])
        );

        prune_unheld(&conn, &HashSet::from(["c.md".to_string()])).unwrap();
        assert!(unheld(&conn).unwrap().is_empty());
    }

    #[test]
    fn a_settle_and_a_flag_read_only_the_rows_that_wait_or_say_something() {
        let conn = crate::store::open_in_memory().unwrap();
        let insert = |path: &str, held: Option<&str>, writes: &str| {
            conn.execute(
                "INSERT INTO folder_files (path, item_id, content_hash, links, edge_lines, hold, hold_detail, writes, seen_at)
                 VALUES (?1, ?1, 'h', '[]', '[]', iif(?2 IS NULL, NULL, 'refused'), ?2, ?3, 'then')",
                rusqlite::params![path, held, writes],
            )
            .unwrap();
        };
        let landing = r#"{"landing":{"before":null}}"#;
        let refused = r#"{"refused":[{"change":"initial_placement","save":1,"reason":"r"}]}"#;
        insert("a.md", None, "{}");
        insert("b.md", None, landing);
        insert("c.md", Some("too big"), "{}");
        insert("d.md", None, refused);
        insert("e.md", None, r#"{"queued":[]}"#);
        insert("f.md", None, "not json");

        let paths =
            |rows: Vec<super::Bound>| rows.into_iter().map(|row| row.path).collect::<Vec<_>>();
        let error = super::bound_landing(&conn).map(paths).unwrap_err();
        assert!(error.to_string().contains("f.md"), "{error}");
        let error = super::bound_held_or_refused(&conn).map(paths).unwrap_err();
        assert!(error.to_string().contains("f.md"), "{error}");
        conn.execute("DELETE FROM folder_files WHERE path = 'f.md'", [])
            .unwrap();
        assert_eq!(paths(super::bound_landing(&conn).unwrap()), ["b.md"]);
        assert_eq!(
            paths(super::bound_held_or_refused(&conn).unwrap()),
            ["c.md", "d.md"]
        );
    }

    fn bound_with(path: &str, bases: super::super::bases::Bases) -> super::Bound {
        super::Bound {
            path: path.into(),
            item_id: path.into(),
            identity: None,
            volume: super::Volume::Own,
            content_hash: "h".into(),
            presentation: None,
            blob: None,
            written_hash: None,
            links: Vec::new(),
            embeds: Vec::new(),
            lines: Vec::new(),
            edit_line: None,
            held: None,
            writes: super::Writes::default(),
            bases,
        }
    }

    // What a person writes into an item that the record keeps: the names of the fields a file shows apart.
    fn kept_from_a_person(text: &str) -> super::super::bases::Bases {
        use super::super::bases::{Apart, Bases, Generation};
        let apart = Apart {
            version: 1,
            fingerprint: None,
            held: None,
            owed: false,
            copy: None,
        };
        Bases::of(Generation {
            apart: [(text.to_string(), apart)].into(),
            ..Generation::written(1, None, Some(1))
        })
    }

    fn marked(
        conn: &rusqlite::Connection,
        find: fn(&rusqlite::Connection) -> Result<Vec<super::Bound>, crate::error::CoreError>,
    ) -> Vec<String> {
        find(conn)
            .unwrap()
            .into_iter()
            .map(|bound| bound.path)
            .collect()
    }

    // One binding carries each real mark, and three carry a mark's name where a person wrote it.
    fn bound_with_marks_and_names(conn: &rusqlite::Connection) {
        use super::super::bases::{Bases, Generation, How};
        for text in ["copy_of", "placement_due", "sent"] {
            super::bind(
                conn,
                &bound_with(&format!("{text}.md"), kept_from_a_person(text)),
            )
            .unwrap();
        }
        let mut copy = Bases::fresh();
        copy.copy_of = Some("original".into());
        super::bind(conn, &bound_with("copy.md", copy)).unwrap();
        let mut due = Bases::fresh();
        due.placement_due = true;
        super::bind(conn, &bound_with("due.md", due)).unwrap();
        let sending = Bases::of(Generation {
            how: How::Sent {
                write: "w".into(),
                outside: false,
            },
            ..Generation::written(1, None, Some(1))
        });
        super::bind(conn, &bound_with("sending.md", sending)).unwrap();
    }

    #[test]
    fn only_a_mark_binds_a_file_to_a_conflicted_copy() {
        let conn = crate::store::open_in_memory().unwrap();
        bound_with_marks_and_names(&conn);
        assert_eq!(marked(&conn, super::bound_to_copies), ["copy.md"]);
    }

    #[test]
    fn only_a_mark_makes_a_copys_placement_due() {
        let conn = crate::store::open_in_memory().unwrap();
        bound_with_marks_and_names(&conn);
        assert_eq!(marked(&conn, super::bound_placement_due), ["due.md"]);
    }

    #[test]
    fn only_a_send_not_yet_answered_makes_a_binding_sending() {
        let conn = crate::store::open_in_memory().unwrap();
        bound_with_marks_and_names(&conn);
        let sending: Vec<String> = super::records_sending(&conn)
            .unwrap()
            .into_iter()
            .map(|record| record.bound.path)
            .collect();
        assert_eq!(sending, ["sending.md"]);
    }

    #[test]
    fn a_settle_leaves_a_sibling_that_waits_to_land_for_its_own_settle() {
        let core = crate::Core::open_in_memory(None).unwrap();
        let conn = core.conn().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let root =
            crate::directory::Directory::open(&folder.path().canonicalize().unwrap()).unwrap();
        std::fs::write(folder.path().join("a.md"), "landed").unwrap();
        let insert = |path: &str, hash: &str, writes: &str| {
            conn.execute(
                "INSERT INTO folder_files (path, item_id, content_hash, links, edge_lines, writes, seen_at)
                 VALUES (?1, 'x', ?2, '[]', '[]', ?3, 'then')",
                rusqlite::params![path, hash, writes],
            )
            .unwrap();
        };
        insert("b.md", "earlier", "{}");
        let earlier = super::bound_at(&conn, "b.md").unwrap().unwrap();
        let landing = |before: Option<super::Bound>| {
            serde_json::to_string(&super::Writes {
                landing: Some(super::Landing {
                    before: before.map(Box::new),
                }),
                ..super::Writes::default()
            })
            .unwrap()
        };
        insert("a.md", &super::hash(b"landed"), &landing(None));
        conn.execute(
            "UPDATE folder_files SET writes = ?1 WHERE path = 'b.md'",
            [landing(Some(earlier))],
        )
        .unwrap();
        super::journal_missing(&conn, "b.md", "x").unwrap();

        super::settle_landings(&conn, &root, &HashSet::new()).unwrap();

        assert!(super::bound_landing(&conn).unwrap().is_empty());
        assert_eq!(
            super::bound_at(&conn, "b.md")
                .unwrap()
                .unwrap()
                .content_hash,
            "earlier"
        );
        assert_eq!(super::journaled(&conn).unwrap().len(), 1);
    }

    #[test]
    fn a_record_of_lines_or_writes_that_does_not_read_is_refused_not_read_as_empty() {
        let conn = crate::store::open_in_memory().unwrap();
        let row = |lines: &str, writes: &str| {
            conn.execute("DELETE FROM folder_files", []).unwrap();
            conn.execute(
                "INSERT INTO folder_files (path, item_id, content_hash, links, edge_lines, writes, seen_at)
                 VALUES ('a.md', 'item', 'h', '[]', ?1, ?2, 'then')",
                [lines, writes],
            )
            .unwrap();
        };
        let line = r#"[{"edge_type":"parent-of","end":"to","other":"shelf"}]"#;
        // The witness: this build's records, and the column's default, read.
        row(line, "{}");
        let bound = super::bound_at(&conn, "a.md").unwrap().unwrap();
        assert_eq!(bound.lines.len(), 1);
        assert_eq!(bound.writes, super::Writes::default());
        assert_eq!(super::unreadable_record(&conn).unwrap(), None);

        for (lines, writes) in [
            (
                r#"[{"edge_type":"parent-of","end":"target","other":"shelf"}]"#,
                "{}",
            ),
            (
                "[]",
                r#"{"save":1,"queued":[],"refused":[{"change":{"edge":{"line":{"edge_type":"parent-of","end":"source","other":"shelf"},"shown":true}},"save":1,"reason":"r"}]}"#,
            ),
        ] {
            row(lines, writes);
            let error = super::bound_at(&conn, "a.md").unwrap_err().to_string();
            assert!(error.contains("a.md"), "{error}");
            assert!(super::every_bound(&conn).is_err());
            assert_eq!(
                super::unreadable_record(&conn).unwrap().as_deref(),
                Some("a.md")
            );
        }
    }

    fn digest_of_only_row(conn: &rusqlite::Connection) -> (String, super::Binding) {
        let mut all = bindings(conn).unwrap();
        assert_eq!(all.len(), 1);
        all.drain().next().unwrap()
    }

    #[test]
    fn a_binding_changes_with_each_bound_column_and_not_with_when_it_was_seen() {
        let conn = crate::store::open_in_memory().unwrap();
        let columns: Vec<&str> = BOUND_COLUMNS.split(", ").collect();

        let mut table: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('folder_files') WHERE name <> 'seen_at'")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let mut named: Vec<String> = columns.iter().map(|name| name.to_string()).collect();
        table.sort();
        named.sort();
        assert_eq!(named, table);

        let row = |conn: &rusqlite::Connection| {
            conn.execute("DELETE FROM folder_files", []).unwrap();
            conn.execute(
                "INSERT INTO folder_files (path, item_id, identity, content_hash, written_hash, links, edge_lines, edit_line, writes, presentation, blob, embeds, seen_at, hold, hold_detail)
                 VALUES ('a.md', 'item', 'id', 'hash', NULL, '[]', '[]', 1, '{}', NULL, NULL, NULL, 'then', 'refused', 'why')",
                [],
            )
            .unwrap();
        };
        row(&conn);
        let (_, before) = digest_of_only_row(&conn);

        for column in &columns {
            row(&conn);
            let changed = match *column {
                "edit_line" => "2",
                "hold" => "'over_limit'",
                _ => "'changed'",
            };
            conn.execute(&format!("UPDATE folder_files SET {column} = {changed}"), [])
                .unwrap();
            let (_, after) = digest_of_only_row(&conn);
            assert_ne!(
                after, before,
                "changing {column} left the binding as it was"
            );
        }

        row(&conn);
        conn.execute("UPDATE folder_files SET hold_detail = 'x'", [])
            .unwrap();
        let (_, held) = digest_of_only_row(&conn);
        row(&conn);
        conn.execute("UPDATE folder_files SET blob = 'x'", [])
            .unwrap();
        assert_ne!(digest_of_only_row(&conn).1, held);

        row(&conn);
        conn.execute("UPDATE folder_files SET seen_at = 'now'", [])
            .unwrap();
        assert_eq!(digest_of_only_row(&conn).1, before);
    }
}
