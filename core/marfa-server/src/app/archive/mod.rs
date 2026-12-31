//! Exports: NDJSON lines, and the archive a restore reads, selected in one snapshot.

pub mod checks;
mod lines;
pub mod restore;
mod send;
mod spool;
pub(crate) mod tar;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use bytes::Bytes;
use serde_json::{Map, Value, json};
use tokio::sync::{Semaphore, mpsc, oneshot};

use super::App;
use super::access::{Caller, Levers, Permission};
use super::backups::parts::{self, Cut, Part};
use super::blobs::carry::{self, Carried, Copy};
use super::blobs::{Hash, Room, Scratch, references};
use super::clock::Stamp;
use super::faults::{ARCHIVE_LINE_LANE, FAIL_EXPORT_READ, HOLD_EXPORT_PAGE};
use super::items::{self, Archived, Reader, reading, reading_background};
use super::query::{self, Ask};
use super::refusal::{Code, Refusal, Result};
use super::tables::archive::{ArchivedRow, CarriedTable, Rows};
use super::{
    backups, connectors, edge_types, edges, plugins, provenance, sources, stored, tables, vendors,
};
use crate::db::io_refusal;
use crate::settings::registry::{self, MAX_BULK_REQUEST_BYTES};
pub use spool::Sealed;
use spool::{Lines, Spooled};

pub const VERSION: u64 = 6;
pub const ROW_VERSIONS_SINCE: u64 = 6;
pub const FORMAT: &str = "marfa-archive";
pub const LINE_CAP: usize = 64 * 1024 * 1024;
pub const LARGEST_BULK: usize = LINE_CAP / 2;
/// The entries an archive holds, in the order it holds them, before its `blobs/` entries.
pub const ENTRIES: [&str; 7] = [MANIFEST, FILES, INSTANCE, ITEMS, VERSIONS, EDGES, ROWS];
pub const MANIFEST: &str = "manifest.json";
pub const FILES: &str = "files.ndjson.gz";
pub const INSTANCE: &str = "instance.ndjson.gz";
pub const ITEMS: &str = "items.ndjson.gz";
pub const VERSIONS: &str = "versions.ndjson.gz";
pub const EDGES: &str = "edges.ndjson.gz";
pub const ROWS: &str = "rows.ndjson.gz";
pub const BLOBS: &str = "blobs/";
const PAGE: i64 = 500;
const EDGE_PAGE: i64 = 1000;
/// A page takes items while their stored size is under this, and always at least one.
const PAGE_BYTES: usize = 256 * 1024;
const LINE_BYTES: usize = 1024;
const QUEUED: usize = 4;

/// An export's body. It ends cleanly only once the sender has said it finished.
pub struct Body {
    chunks: mpsc::Receiver<Bytes>,
    finished: Option<oneshot::Receiver<()>>,
}

struct Sender {
    chunks: mpsc::Sender<Bytes>,
    finished: oneshot::Sender<()>,
}

fn channel(queued: usize) -> (Sender, Body) {
    let (chunks, receiver) = mpsc::channel(queued);
    let (finished, told) = oneshot::channel();
    (
        Sender { chunks, finished },
        Body {
            chunks: receiver,
            finished: Some(told),
        },
    )
}

impl Sender {
    fn finish(self) {
        let _ = self.finished.send(());
    }
}

impl Body {
    pub fn poll_chunk(&mut self, context: &mut Context<'_>) -> Poll<Option<io::Result<Bytes>>> {
        if let Some(chunk) = std::task::ready!(self.chunks.poll_recv(context)) {
            return Poll::Ready(Some(Ok(chunk)));
        }
        let Some(finished) = self.finished.as_mut() else {
            return Poll::Ready(None);
        };
        let told = std::task::ready!(Pin::new(finished).poll(context));
        self.finished = None;
        match told {
            Ok(()) => Poll::Ready(None),
            Err(_) => Poll::Ready(Some(Err(io::Error::other("the export ended short")))),
        }
    }
}

#[derive(Clone, Debug, Default)]
struct ItemNeed {
    rows: BTreeSet<(String, String)>,
    namespaces: BTreeSet<String>,
    types: BTreeSet<String>,
}

#[derive(Clone, Debug, Default)]
struct InstanceNeed {
    permissions: Vec<Permission>,
    sources: BTreeMap<String, BTreeSet<String>>,
    rows: BTreeSet<(String, String)>,
    /// Each vendor a line names, judged at send on the types registered then.
    vendors: BTreeSet<String>,
}

impl InstanceNeed {
    fn permission(&mut self, permission: Permission) {
        if !self.permissions.contains(&permission) {
            self.permissions.push(permission);
        }
    }
}

#[derive(Clone, Debug, Default)]
struct EdgeNeed(BTreeSet<(String, String)>);

#[derive(Clone, Debug, Default)]
struct RowNeed {
    hosts: BTreeSet<(String, String)>,
    types: BTreeSet<String>,
    unheld: bool,
}

struct Prepared<R = Spooled<RowNeed>> {
    created_at: Stamp,
    manifest: Vec<u8>,
    /// `None` for a backup until the files no store gave are known.
    files: Option<Spooled<()>>,
    instance: Spooled<InstanceNeed>,
    items: Spooled<ItemNeed>,
    versions: Spooled<ItemNeed>,
    edges: Spooled<EdgeNeed>,
    rows: R,
    blobs: Vec<(Carried, String)>,
}

pub enum RowPart {
    Written { sealed: Sealed, mark: String },
    Reused(Part),
}

pub struct Out {
    pub part: Part,
    pub bytes: Option<Sealed>,
}

pub struct Parted {
    pub archive: Map<String, Value>,
    pub parts: Vec<Out>,
}

#[derive(serde::Serialize)]
struct FileLine {
    hash: String,
    mime_type: Option<String>,
    size_bytes: Option<u64>,
    state: &'static str,
}

const CARRIED: &str = "carried";
const NOT_CARRIED: &str = "not_carried";
const LOST: &str = "lost";

pub struct Taken {
    pub created_at: Stamp,
    pub changes: i64,
    pub files: Vec<String>,
    pub in_store: Vec<String>,
    prepared: Prepared<Vec<RowPart>>,
    listing: Vec<FileLine>,
    scratch: Scratch,
}

impl Taken {
    pub async fn parts(self, app: &Arc<App>, lost: &[String]) -> Result<Parted> {
        let Taken {
            prepared,
            mut listing,
            scratch,
            ..
        } = self;
        let lost: HashSet<&str> = lost.iter().map(String::as_str).collect();
        for line in &mut listing {
            if lost.contains(line.hash.as_str()) {
                line.state = LOST;
            }
        }
        let (room, cap) = (app.room(), app.archive_line_cap());
        let files = tokio::task::spawn_blocking(move || spool_files(scratch, room, cap, &listing))
            .await
            .map_err(|_| Refusal::internal("a backup's files were not spooled"))??;
        let archive = match serde_json::from_slice(&prepared.manifest) {
            Ok(Value::Object(archive)) => archive,
            _ => return Err(Refusal::internal("an archive's manifest did not read back")),
        };
        let written = |entry: &str, sealed: Sealed, mark: Option<String>| Out {
            part: Part {
                entry: entry.to_string(),
                sha256: sealed.sha256.clone(),
                size_bytes: sealed.size,
                lines: sealed.lines,
                mark,
            },
            bytes: Some(sealed),
        };
        let mut parts = vec![
            written(FILES, files.sealed(), None),
            written(INSTANCE, prepared.instance.sealed(), None),
            written(ITEMS, prepared.items.sealed(), None),
            written(VERSIONS, prepared.versions.sealed(), None),
            written(EDGES, prepared.edges.sealed(), None),
        ];
        for row in prepared.rows {
            parts.push(match row {
                RowPart::Written { sealed, mark } => written(ROWS, sealed, Some(mark)),
                RowPart::Reused(part) => Out { part, bytes: None },
            });
        }
        Ok(Parted { archive, parts })
    }
}

/// Writes `files.ndjson.gz`. It blocks.
fn spool_files(
    scratch: Scratch,
    room: Room,
    cap: usize,
    listing: &[FileLine],
) -> Result<Spooled<()>> {
    let mut files: Lines<()> = Lines::new(scratch, room);
    for line in listing {
        let text = print(line)?;
        fits(FILES, files.lines + 1, &text, cap)?;
        files.push(&text, |_| ())?;
    }
    files.finish()
}

fn fits(entry: &str, line: u64, text: &str, cap: usize) -> Result<()> {
    if text.len() > cap {
        return Err(Refusal::internal(&format!(
            "line {line} of {entry} takes {} bytes, more than the {cap} a restore reads, so no \
             archive was written",
            text.len()
        )));
    }
    Ok(())
}

struct Snapshot {
    changes: i64,
    in_store: Vec<String>,
    files: Vec<String>,
}

struct Selected<R> {
    instance: Spooled<InstanceNeed>,
    items: Spooled<ItemNeed>,
    versions: Spooled<ItemNeed>,
    edges: Spooled<EdgeNeed>,
    rows: R,
    row_count: u64,
    counts: Map<String, Value>,
    unreadable: Vec<&'static str>,
    listed: Vec<Carried>,
    missing: BTreeSet<String>,
    backup: Option<Snapshot>,
}

pub fn writer() -> String {
    format!("marfa-server {}", super::instance::VERSION)
}

fn print(value: &impl serde::Serialize) -> Result<String> {
    serde_json::to_string(value).map_err(|_| Refusal::internal("an export line did not print"))
}

fn page(read: &Reader<'_, '_>, ask: &Ask, after: i64, limit: i64) -> Result<Vec<i64>> {
    let chosen = query::selected(read, ask, after, limit)?;
    let taken = cut(chosen.iter().map(|next| next.stored));
    Ok(chosen
        .into_iter()
        .take(taken)
        .map(|next| next.seq)
        .collect())
}

fn cut(sizes: impl IntoIterator<Item = usize>) -> usize {
    let mut held = 0usize;
    sizes
        .into_iter()
        .take_while(|size| {
            let room = held < PAGE_BYTES;
            held = held.saturating_add(size.saturating_add(LINE_BYTES));
            room
        })
        .count()
}

fn line_value(line: &str) -> Result<Value> {
    serde_json::from_str(line).map_err(|_| Refusal::internal("an export line did not read back"))
}

fn reads_row(read: &Reader<'_, '_>, row: &Archived) -> Result<bool> {
    let caller = &read.caller;
    Ok(caller.may_read_type(&row.type_id)
        && caller
            .levers()?
            .lists(&read.catalog.rules, &row.type_id, &row.source)
        && row
            .namespaces
            .iter()
            .all(|name| caller.may_read_extension(name))
        && row
            .mark_type
            .iter()
            .all(|type_id| caller.may_read_type(type_id)))
}

fn unrestorable(refused: &checks::Refused) -> Refusal {
    let refusal = Refusal::new(
        Code::ExportEntryUnrestorable,
        format!(
            "No archive was made, because a restore would refuse or skip an item or edge this \
             instance holds: {}. {} Then try again.",
            refused.refusal.message.trim_end_matches('.'),
            refused.advice()
        ),
    )
    .with_detail("entry", refused.entry());
    match refused.least_setting() {
        Some(least) => refusal
            .with_detail("setting", MAX_BULK_REQUEST_BYTES.entry.key)
            .with_detail("least_value", least),
        None => refusal,
    }
}

fn enforcement_unreadable() -> Refusal {
    Refusal::new(
        Code::EnforcementUnreadable,
        "No archive was sent, because this instance's enforcement settings can't be read. Set \
         them again, then export again.",
    )
    .with_detail("setting", "enforcement")
}

// Archives that select their rows at once. Each writes its files meanwhile, so while the blob
// folder does not answer they hold only half of the database's readers.
pub struct Permit(Arc<Semaphore>);

impl Default for Permit {
    fn default() -> Permit {
        Permit(Arc::new(Semaphore::new(super::READERS / 2)))
    }
}

impl App {
    pub fn archive_line_cap(&self) -> usize {
        self.faults
            .limit(ARCHIVE_LINE_LANE)
            .and_then(|lowered| usize::try_from(lowered).ok())
            .map_or(LINE_CAP, |lowered| lowered.min(LINE_CAP))
    }

    /// Every refusal comes before the first byte.
    pub async fn export_archive(
        self: &Arc<App>,
        caller: &Caller,
        ask: Ask,
        files: bool,
    ) -> Result<(Body, Stamp)> {
        let rows = WholeRows {
            scratch: self.scratch().await?,
            room: self.room(),
        };
        let (prepared, _) = self.prepare_archive(caller, ask, files, None, rows).await?;
        let created = prepared.created_at;
        self.audit_export(caller, "archive").await?;
        let (sender, body) = channel(QUEUED);
        let (app, caller) = (self.clone(), caller.clone());
        tokio::spawn(provenance::carried(async move {
            send::archive(app, caller, prepared, sender).await
        }));
        Ok((body, created))
    }

    /// File names and rows come from the same snapshot, including reused row parts.
    pub async fn backup_archive(
        self: &Arc<App>,
        backup_store: &str,
        reuse: HashMap<String, Part>,
    ) -> Result<Taken> {
        let ask = Ask {
            hidden: true,
            ..Ask::default()
        };
        let rows = PartedRows {
            reuse,
            room: self.room().ticking(&self.backups.progress),
            scratches: Box::new(self.scratches()),
        };
        let backup_store = Some(backup_store.to_string());
        let (prepared, snapshot) = self
            .prepare_archive(&Caller::Server, ask, false, backup_store, rows)
            .await?;
        let Some((
            Snapshot {
                changes,
                files,
                in_store,
            },
            listing,
            scratch,
        )) = snapshot
        else {
            return Err(Refusal::internal("a backup's snapshot was not kept"));
        };
        Ok(Taken {
            created_at: prepared.created_at,
            changes,
            files,
            in_store,
            prepared,
            listing,
            scratch,
        })
    }

    async fn audit_export(&self, caller: &Caller, format: &'static str) -> Result<()> {
        self.write(caller, "export.run", move |unit| {
            unit.audit_set("export", Some(json!({ "format": format })))
        })
        .await
    }

    async fn prepare_archive<W: RowSink>(
        &self,
        caller: &Caller,
        ask: Ask,
        files: bool,
        backup_store: Option<String>,
        rows: W,
    ) -> Result<(Prepared<W::Out>, Option<(Snapshot, Vec<FileLine>, Scratch)>)> {
        let created_at = self.clock.instant();
        let scratch = [
            self.scratch().await?,
            self.scratch().await?,
            self.scratch().await?,
            self.scratch().await?,
        ];
        let files_scratch = self.scratch().await?;
        let room = match &backup_store {
            Some(_) => self.room().ticking(&self.backups.progress),
            None => self.room(),
        };
        let caps = Caps {
            bulk: self.bulk_cap(),
            line: self.archive_line_cap(),
        };
        let selecting = self.archiving.0.clone().acquire_owned().await;
        // It goes with the read, which keeps its reader after a client that leaves.
        let selecting =
            selecting.map_err(|_| Refusal::internal("the archive permit has closed"))?;
        let selected = match backup_store {
            None => {
                reading(self, caller, move |read| {
                    let _selecting = selecting;
                    select(read, &ask, scratch, room, caps, None, rows)
                })
                .await?
            }
            Some(backup_store) => {
                reading_background(self, caller, move |read| {
                    let _selecting = selecting;
                    select(read, &ask, scratch, room, caps, Some(&backup_store), rows)
                })
                .await?
            }
        };
        let copies = if files {
            self.whole_copies(&selected.listed).await?
        } else {
            selected.listed.iter().map(|_| Copy::Missing).collect()
        };
        let mut listing: BTreeMap<String, FileLine> = selected
            .missing
            .into_iter()
            .map(|hash| {
                let line = FileLine {
                    hash: hash.clone(),
                    mime_type: None,
                    size_bytes: None,
                    state: NOT_CARRIED,
                };
                (hash, line)
            })
            .collect();
        let mut blobs = Vec::new();
        for (carried, copy) in selected.listed.into_iter().zip(copies) {
            let hash = carried.blob.hash.as_str().to_string();
            let state = match copy {
                Copy::Whole(store) => {
                    blobs.push((carried.clone(), store));
                    CARRIED
                }
                Copy::Missing => NOT_CARRIED,
            };
            let line = FileLine {
                hash: hash.clone(),
                mime_type: Some(carried.blob.mime_type.clone()),
                size_bytes: Some(carried.blob.size_bytes),
                state,
            };
            listing.insert(hash, line);
        }
        let mut manifest = Map::new();
        manifest.insert("version".into(), VERSION.into());
        manifest.insert("format".into(), FORMAT.into());
        manifest.insert("written_by".into(), writer().into());
        manifest.insert("created_at".into(), created_at.text().into());
        manifest.insert("instance_id".into(), self.instance_id.clone().into());
        manifest.insert("file_count".into(), listing.len().into());
        manifest.insert("item_count".into(), selected.items.lines.into());
        manifest.insert("version_count".into(), selected.versions.lines.into());
        manifest.insert("edge_count".into(), selected.edges.lines.into());
        manifest.insert("row_count".into(), selected.row_count.into());
        manifest.insert("blob_count".into(), blobs.len().into());
        manifest.extend(selected.counts);
        if !selected.unreadable.is_empty() {
            manifest.insert("unreadable".into(), selected.unreadable.into());
        }
        let manifest = print(&Value::Object(manifest))?;
        fits(MANIFEST, 1, &manifest, caps.line)?;
        let listing: Vec<FileLine> = listing.into_values().collect();
        let (files, snapshot) = match selected.backup {
            None => {
                let room = self.room();
                let spooled = tokio::task::spawn_blocking(move || {
                    spool_files(files_scratch, room, caps.line, &listing)
                })
                .await
                .map_err(|_| Refusal::internal("an export's files were not spooled"))??;
                (Some(spooled), None)
            }
            Some(snapshot) => (None, Some((snapshot, listing, files_scratch))),
        };
        reading(self, caller, |_| Ok(())).await?;
        let prepared = Prepared {
            created_at,
            manifest: manifest.into_bytes(),
            files,
            instance: selected.instance,
            items: selected.items,
            versions: selected.versions,
            edges: selected.edges,
            rows: selected.rows,
            blobs,
        };
        Ok((prepared, snapshot))
    }
}

#[derive(Clone, Copy)]
struct Caps {
    bulk: usize,
    line: usize,
}

fn select<W: RowSink>(
    read: &Reader<'_, '_>,
    ask: &Ask,
    [instance, items, versions, edges]: [Scratch; 4],
    room: Room,
    caps: Caps,
    backup_store: Option<&str>,
    rows: W,
) -> Result<Selected<W::Out>> {
    let Caps { bulk: cap, line } = caps;
    let mut items: Lines<ItemNeed> = Lines::new(items, room.clone());
    let mut versions: Lines<ItemNeed> = Lines::new(versions, room.clone());
    let mut edges: Lines<EdgeNeed> = Lines::new(edges, room.clone());
    let mut instance: Lines<InstanceNeed> = Lines::new(instance, room);
    let caller = &read.caller;
    let catalog = &read.catalog;
    if let Some(type_id) = catalog.unreadable.first() {
        return Err(Refusal::internal(&format!(
            "the stored definition of type {type_id} does not read, so no archive holds it"
        )));
    }
    let manages_connectors = caller.holds(Permission::ConnectorsManage);
    let connectors::Archived {
        states,
        agreements,
        purged_links,
    } = if manages_connectors {
        connectors::archived(read.tx)?
    } else {
        connectors::Archived::default()
    };
    let agreed: HashSet<&str> = agreements
        .iter()
        .map(|(_, held)| held.item_id.as_str())
        .collect();
    let mut carried_ids: HashMap<String, (String, String)> = HashMap::new();
    let mut carried_sources: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut digests: BTreeSet<String> = BTreeSet::new();
    let mut file_refs: BTreeSet<String> = BTreeSet::new();
    let mut selected: Vec<i64> = Vec::new();
    let mut after = 0;
    loop {
        read.faults().hold_blocking(HOLD_EXPORT_PAGE);
        if read.faults().fail(FAIL_EXPORT_READ, None) {
            return Err(io_refusal());
        }
        let seqs = page(read, ask, after, PAGE)?;
        let Some(last) = seqs.last() else {
            break;
        };
        after = *last;
        read.hydrating();
        let held = items::archived(
            read.tx,
            caller,
            catalog,
            &read.read_only,
            &read.links,
            &seqs,
            true,
        )?;
        for row in held {
            let value = line_value(&row.line)?;
            checks::item(catalog, cap, &value, items.lines as usize + 1)
                .map_err(|refused| unrestorable(&refused))?;
            if row.line.len() > line {
                let refused = checks::too_long(
                    checks::Kind::Item,
                    &row.id,
                    &row.type_id,
                    None,
                    checks::binned(&value),
                    row.line.len(),
                    line,
                );
                return Err(unrestorable(&refused));
            }
            items.push(&row.line, |need| {
                need.rows.insert((row.type_id.clone(), row.source.clone()));
                need.namespaces.extend(row.namespaces.iter().cloned());
                need.types.extend(row.mark_type.iter().cloned());
            })?;
            items::versions(read.tx, caller, catalog, &row, |version| {
                let value = line_value(&version.line)?;
                checks::version(cap, &value, versions.lines as usize + 1)
                    .map_err(|refused| unrestorable(&refused))?;
                if version.line.len() > line {
                    let field = format!("versions.{}", version.version);
                    let refused = checks::too_long(
                        checks::Kind::Item,
                        &row.id,
                        &row.type_id,
                        Some(&field),
                        false,
                        version.line.len(),
                        line,
                    );
                    return Err(unrestorable(&refused));
                }
                versions.push(&version.line, |need| {
                    need.rows.insert((row.type_id.clone(), row.source.clone()));
                    need.types.insert(version.type_id.clone());
                })?;
                digests.extend(version.digests);
                file_refs.extend(version.file_refs);
                Ok(())
            })?;
            if agreed.contains(row.id.as_str()) {
                carried_ids.insert(row.id.clone(), (row.type_id.clone(), row.source.clone()));
            }
            carried_sources
                .entry(row.source)
                .or_default()
                .insert(row.type_id);
            digests.extend(row.digests);
            file_refs.extend(row.file_refs);
        }
        selected.extend(seqs);
    }
    let mut after = 0;
    loop {
        let page = edges::with_ends(read.tx, after, EDGE_PAGE)?;
        let Some(last) = page.last() else {
            break;
        };
        after = last.edge.seq();
        for edges::Ended {
            edge,
            from,
            to,
            lending,
        } in page
        {
            let both = selected.binary_search(&from.seq).is_ok()
                && selected.binary_search(&to.seq).is_ok();
            if !both || !caller.may_read_edge(&edge.edge_type, &from.type_id) {
                continue;
            }
            let text = format!(
                "{{\"edge\":{},\"lending_blobs\":{}}}",
                edge.archive_line()?,
                print(&lending)?
            );
            let value = line_value(&text)?;
            let ends = |id: &str| {
                if id == edge.from_id {
                    Some(checks::End {
                        type_id: &from.type_id,
                    })
                } else if id == edge.to_id {
                    Some(checks::End {
                        type_id: &to.type_id,
                    })
                } else {
                    None
                }
            };
            checks::edge(catalog, cap, &value, edges.lines as usize + 1, ends)
                .map_err(|refused| unrestorable(&refused))?;
            if text.len() > line {
                let refused = checks::too_long(
                    checks::Kind::Edge,
                    &edge.id,
                    &edge.edge_type,
                    None,
                    false,
                    text.len(),
                    line,
                );
                return Err(unrestorable(&refused));
            }
            edges.push(&text, |need| {
                need.0
                    .insert((edge.edge_type.clone(), from.type_id.clone()));
            })?;
            digests.extend(references::digests(&items::parsed(&edge.properties)?));
        }
    }
    let carried = tables::archive::carried(read, |seq| selected.binary_search(&seq).is_ok())?;
    let (rows, row_count) = rows.write(read, &carried, line)?;
    let mut listed = Vec::new();
    let mut missing = BTreeSet::new();
    for digest in digests.union(&file_refs) {
        let Ok(hash) = Hash::parse(digest) else {
            continue;
        };
        match carry::carried(read.tx, caller, &hash)? {
            Some(carried) => listed.push(carried),
            None if file_refs.contains(digest) => {
                missing.insert(digest.clone());
            }
            None => {}
        }
    }
    let mut counts = Map::new();
    let mut count = |name: &str,
                     lines: &mut Lines<InstanceNeed>,
                     values: Vec<(String, InstanceNeed)>|
     -> Result<()> {
        counts.insert(name.into(), values.len().into());
        for (value, need) in values {
            fits(INSTANCE, lines.lines + 1, &value, line)?;
            lines.push(&value, |open| {
                for permission in need.permissions {
                    open.permission(permission);
                }
                for (source, types) in need.sources {
                    open.sources.entry(source).or_default().extend(types);
                }
                open.rows.extend(need.rows);
                open.vendors.extend(need.vendors);
            })?;
        }
        Ok(())
    };
    let needing = |permission: Option<Permission>| {
        let mut need = InstanceNeed::default();
        need.permissions.extend(permission);
        need
    };
    let mut types = Vec::new();
    let mut icons = Vec::new();
    for id in catalog.types.ids() {
        if let Some(provenance) = catalog
            .provenance
            .get(id)
            .filter(|held| held.origin != crate::app::catalog::Origin::Platform)
            && let Some(definition) = catalog.types.get(id)
        {
            types.push((
                print(&json!({
                    "type": definition,
                    "provenance": crate::app::catalog::provenance_json(Some(provenance)),
                }))?,
                needing(None),
            ));
        }
        if let Some(icon) = catalog.types.icon_of(id) {
            icons.push((
                print(&json!({ "type_icon": { "type_id": id, "icon": icon } }))?,
                needing(None),
            ));
        }
    }
    count("type_count", &mut instance, types)?;
    let registering = edge_types::registering_plugins(read.tx)?;
    let edge_types = catalog
        .edge_types
        .iter()
        .map(|definition| {
            let mut line = json!({ "edge_type": definition });
            if let Some(plugin) = definition
                .get("id")
                .and_then(Value::as_str)
                .and_then(|id| registering.get(id))
            {
                line["provenance"] = json!({ "plugin": plugin });
            }
            Ok((print(&line)?, needing(None)))
        })
        .collect::<Result<_>>()?;
    count("edge_type_count", &mut instance, edge_types)?;
    let plugin_lines = plugins::archive_lines(read.tx)?
        .iter()
        .map(|line| Ok((print(line)?, needing(None))))
        .collect::<Result<_>>()?;
    count("plugin_count", &mut instance, plugin_lines)?;
    count("type_icon_count", &mut instance, icons)?;
    let direct = matches!(caller, Caller::Server);
    let named = sources::named(read.tx)?
        .into_iter()
        .filter(|named| direct || carried_sources.contains_key(&named.source))
        .map(|named| {
            let mut need = needing(None);
            if !direct && let Some(types) = carried_sources.get(&named.source) {
                need.sources.insert(named.source.clone(), types.clone());
            }
            let line = print(&json!({ "source": {
                "source": named.source,
                "name": named.name,
                "mark": named.mark,
            } }))?;
            Ok((line, need))
        })
        .collect::<Result<_>>()?;
    count("source_count", &mut instance, named)?;
    let registered = catalog.types.ids();
    let bound = vendors::list(read.tx)?
        .into_iter()
        .filter(|binding| caller.reads_vendor(&binding.vendor, registered.iter().copied()))
        .map(|binding| {
            let line = print(&json!({ "app_vendor": binding.to_json() }))?;
            let mut need = needing(None);
            need.vendors.insert(binding.vendor);
            Ok((line, need))
        })
        .collect::<Result<_>>()?;
    count("app_vendor_count", &mut instance, bound)?;
    let mut mappings = Vec::new();
    if caller.holds(Permission::ConnectorsManage) {
        for line in super::mapping::archive_lines(read.tx)? {
            mappings.push((print(&line)?, needing(Some(Permission::ConnectorsManage))));
        }
    }
    count("connector_mapping_count", &mut instance, mappings)?;
    let mut settings = Vec::new();
    if caller.holds(Permission::ConfigManage) {
        for (key, text) in stored::rows(read.tx)? {
            let Some(entry) = registry::entry(&key) else {
                continue;
            };
            if entry.named_without_value() {
                settings.push((
                    print(&json!({ "setting": { "key": key, "secret": true } }))?,
                    needing(Some(Permission::ConfigManage)),
                ));
                continue;
            }
            if !entry.carried() {
                continue;
            }
            let value = entry.row_json(&text).map_err(|error| {
                Refusal::internal(&format!("the stored setting {key} does not read: {error}"))
            })?;
            settings.push((
                print(&json!({ "setting": { "key": key, "value": value } }))?,
                needing(Some(Permission::ConfigManage)),
            ));
        }
    }
    count("setting_count", &mut instance, settings)?;
    let mut connector_settings = Vec::new();
    if caller.holds(Permission::ConnectorsManage) {
        for line in super::connector_settings::archive_lines(read.tx)? {
            connector_settings.push((print(&line)?, needing(Some(Permission::ConnectorsManage))));
        }
    }
    count("connector_setting_count", &mut instance, connector_settings)?;
    if !matches!(caller, Caller::Server) && super::config::levers_unreadable(read.tx)? {
        return Err(enforcement_unreadable());
    }
    let mut enforcement = Vec::new();
    let mut unreadable = Vec::new();
    if caller.holds(Permission::ConfigManage)
        && let Some(text) = stored::get(read.tx, super::config::ENFORCEMENT_ROW)?
    {
        match Levers::from_row(&text) {
            Some(levers) => enforcement.push((
                print(&json!({ "enforcement": levers.to_json() }))?,
                needing(Some(Permission::ConfigManage)),
            )),
            None => unreadable.push(super::config::ENFORCEMENT_ROW),
        }
    }
    count("enforcement_count", &mut instance, enforcement)?;
    let documents = states
        .into_iter()
        .map(|(source, state)| {
            let line = print(&json!({ "connector_state": { "source": source, "state": state } }))?;
            Ok((line, needing(Some(Permission::ConnectorsManage))))
        })
        .collect::<Result<_>>()?;
    count("connector_state_count", &mut instance, documents)?;
    let kept = agreements
        .into_iter()
        .filter_map(|(source, held)| {
            let row = carried_ids.get(&held.item_id)?.clone();
            Some((source, held, row))
        })
        .map(|(source, held, row)| {
            let line = print(&json!({ "connector_agreement": {
                "source": source,
                "item_id": held.item_id,
                "waiting": held.waiting,
                "record": held.record,
                "link": held.link,
            } }))?;
            let mut need = needing(Some(Permission::ConnectorsManage));
            need.rows.insert(row);
            Ok((line, need))
        })
        .collect::<Result<_>>()?;
    count("connector_agreement_count", &mut instance, kept)?;
    let purged_links = purged_links
        .into_iter()
        .map(|(source, held)| {
            let line = print(&json!({ "connector_purged_link": {
                "source": source,
                "item_id": held.item_id,
                "link": held.link,
                "purged_at": held.purged_at,
            } }))?;
            Ok((line, needing(Some(Permission::ConnectorsManage))))
        })
        .collect::<Result<_>>()?;
    count("connector_purged_link_count", &mut instance, purged_links)?;
    let backup = match backup_store {
        None => None,
        Some(backup_store) => {
            let named = listed
                .iter()
                .map(|carried| carried.blob.hash.as_str().to_string())
                .chain(missing.iter().cloned());
            let mut in_store = crate::app::blobs::held_in(read.tx, backup_store, named)?;
            in_store.sort();
            let files = listed
                .iter()
                .map(|carried| carried.blob.hash.as_str().to_string())
                .collect();
            Some(Snapshot {
                changes: backups::changes(read.tx)?,
                in_store,
                files,
            })
        }
    };
    Ok(Selected {
        instance: instance.finish()?,
        items: items.finish()?,
        versions: versions.finish()?,
        edges: edges.finish()?,
        rows,
        row_count,
        counts,
        unreadable,
        listed,
        missing,
        backup,
    })
}

trait RowSink: Send + 'static {
    type Out: Send + 'static;

    fn write(
        self,
        read: &Reader<'_, '_>,
        tables: &[CarriedTable],
        line: usize,
    ) -> Result<(Self::Out, u64)>;
}

fn row_text(row: &ArchivedRow, at: u64, cap: usize) -> Result<String> {
    checks::row(&row.line, at as usize, true).map_err(|refused| {
        Refusal::internal(&format!(
            "a stored row does not pass a restore's check: {}",
            refused.refusal.message
        ))
    })?;
    let text = print(&row.line)?;
    fits(ROWS, at, &text, cap)?;
    Ok(text)
}

struct WholeRows {
    scratch: Scratch,
    room: Room,
}

impl RowSink for WholeRows {
    type Out = Spooled<RowNeed>;

    fn write(
        self,
        read: &Reader<'_, '_>,
        tables: &[CarriedTable],
        line: usize,
    ) -> Result<(Spooled<RowNeed>, u64)> {
        let mut rows: Lines<RowNeed> = Lines::new(self.scratch, self.room);
        let mut reader = Rows::of(read);
        for table in tables {
            reader.read(read, table, |row| {
                let text = row_text(&row, rows.lines + 1, line)?;
                rows.push(&text, |need| {
                    need.hosts.insert(row.host);
                    need.types.extend(row.types);
                    need.unheld |= row.unheld;
                })
            })?;
        }
        let rows = rows.finish()?;
        let count = rows.lines;
        Ok((rows, count))
    }
}

/// A backup's rows, a part per run of tables. A run whose mark is a key of `reuse` takes that
/// part: its tables' batches are the ones it was written from, so its rows are not read.
struct PartedRows {
    reuse: HashMap<String, Part>,
    room: Room,
    scratches: Box<dyn Fn() -> Result<Scratch> + Send>,
}

impl RowSink for PartedRows {
    type Out = Vec<RowPart>;

    fn write(
        self,
        read: &Reader<'_, '_>,
        tables: &[CarriedTable],
        line: usize,
    ) -> Result<(Vec<RowPart>, u64)> {
        let cuts: Vec<Cut<'_>> = tables
            .iter()
            .map(|table| Cut {
                item_id: &table.item_id,
                table: &table.table,
                bytes: table.bytes,
            })
            .collect();
        let writer = writer();
        let mut reader = Rows::of(read);
        let (mut out, mut count) = (Vec::new(), 0u64);
        for group in parts::groups(&cuts) {
            let run = &tables[group];
            let mark = parts::mark(
                &writer,
                run.iter().map(|table| {
                    (
                        table.item_id.as_str(),
                        table.table.as_str(),
                        table.last_batch.as_str(),
                    )
                }),
            );
            if let Some(part) = self.reuse.get(&mark) {
                count += part.lines;
                out.push(RowPart::Reused(part.clone()));
                continue;
            }
            let mut rows: Lines<()> = Lines::new((self.scratches)()?, self.room.clone());
            for table in run {
                reader.read(read, table, |row| {
                    let text = row_text(&row, count + rows.lines + 1, line)?;
                    rows.push(&text, |_| ())
                })?;
            }
            let rows = rows.finish()?;
            count += rows.lines;
            out.push(RowPart::Written {
                sealed: rows.sealed(),
                mark,
            });
        }
        if out.is_empty() {
            let empty: Lines<()> = Lines::new((self.scratches)()?, self.room);
            out.push(RowPart::Written {
                sealed: empty.finish()?.sealed(),
                mark: parts::mark(&writer, []),
            });
        }
        Ok((out, count))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeSet, HashMap};
    use std::ffi::{CStr, c_char, c_int, c_void};
    use std::sync::{Mutex, PoisonError};

    use rusqlite::ffi;

    use super::{LINE_BYTES, PAGE_BYTES, cut};
    use crate::app::App;
    use crate::db::Write;
    use crate::settings::{Environment, Settings};

    type Tables = Mutex<BTreeSet<String>>;

    unsafe extern "C" fn note_read(
        tables: *mut c_void,
        action: c_int,
        table: *const c_char,
        _column: *const c_char,
        _database: *const c_char,
        _inside: *const c_char,
    ) -> c_int {
        if action == ffi::SQLITE_READ && !table.is_null() {
            // SAFETY: `tables` is the leaked set `tables_read` gave, and SQLite gives `table` as a string that ends in NUL.
            let (tables, table) = unsafe { (&*tables.cast::<Tables>(), CStr::from_ptr(table)) };
            let mut tables = tables.lock().unwrap_or_else(PoisonError::into_inner);
            tables.insert(table.to_string_lossy().into_owned());
        }
        ffi::SQLITE_OK
    }

    async fn tables_read(app: &std::sync::Arc<App>) -> BTreeSet<String> {
        let tables: &'static Tables = Box::leak(Box::default());
        let noted = app
            .db
            .each_reader(|conn| {
                let told = std::ptr::from_ref(tables).cast_mut().cast();
                // SAFETY: the connection is open, and `tables` lives as long as the process.
                unsafe { ffi::sqlite3_set_authorizer(conn.handle(), Some(note_read), told) }
            })
            .await
            .unwrap();
        assert!(noted.iter().all(|code| *code == ffi::SQLITE_OK));
        app.backup_archive("store", HashMap::new()).await.unwrap();
        tables.lock().unwrap().clone()
    }

    const NOT_KEPT: &[&str] = &[
        "backup_state",
        "blob_copies",
        "blob_references",
        "connectors",
        "instance",
        "plugin_connectors",
        "read_only_generation",
        // A write of rows also updates their item, which counts.
        "table_rows",
        "table_summaries",
    ];

    // SQLite names what a statement reads as it is prepared, and some statements are prepared only
    // where a row like one of these exists.
    const ONE_OF_EACH: &str = "
        INSERT INTO items (seq, id, type, state, tier, source, version, schema_version,
            occurred_at, created_at, updated_at, last_activity_at, properties)
        VALUES (1, '01a2cd11-e45a-7232-a23d-454ad16862f4', 'core.note', 'active', 'library', 's',
            1, 1, '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z',
            '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z', jsonb('{}'));
        INSERT INTO plugins (name, version, title, description, mark, maker, marfa, manifest,
            edge_types, installed_at, updated_at, fingerprint)
        VALUES ('p', '1.0.0', 'P', '', '', '', '', '{\"connector\":{\"source\":\"p\"}}', '[]', '2026-01-01T00:00:00.000Z',
            '2026-01-01T00:00:00.000Z', printf('%064d', 0));
        INSERT INTO connector_mappings (plugin, version, kinds, updated_at)
        VALUES ('p', 1, '{}', '2026-01-01T00:00:00.000Z');
        INSERT INTO plugin_connectors (plugin, source, id, created_at, updated_at)
        VALUES ('p', 'p', 'install', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z');
        INSERT INTO table_summaries (seq, item_seq, table_name, row_count, bytes, last_batch, changed_at)
        VALUES (1, 1, 'lines', 1, 2, '', '2026-01-01T00:00:00.000Z');
        INSERT INTO table_rows (table_seq, id, updated_at, batch, body)
        VALUES (1, '01a2cd11-e45a-7232-a23d-454ad16862f5', '2026-01-01T00:00:00.000Z', 0, jsonb('{}'));
    ";

    #[tokio::test]
    async fn every_table_a_backup_keeps_counts_each_write_as_a_change() {
        let dir = tempfile::tempdir().unwrap();
        let (database, blobs, socket) = (
            dir.path().join("marfa.db"),
            dir.path().join("blobs"),
            dir.path().join("s.sock"),
        );
        let pairs = [
            ("MARFA_DATABASE_PATH", database.to_str().unwrap()),
            ("MARFA_BLOB_PATH", blobs.to_str().unwrap()),
            ("MARFA_CONTROL_SOCKET", socket.to_str().unwrap()),
        ];
        let settings = Settings::read(Environment::from_pairs(&pairs)).unwrap();
        let app = App::start(settings).await.unwrap();
        app.db
            .write(Write::own(), |tx| {
                tx.execute_batch(ONE_OF_EACH)?;
                // The next read takes the catalog from its tables again.
                crate::app::catalog::raise(tx)
            })
            .await
            .unwrap();
        let counted: BTreeSet<(String, String)> = app
            .db
            .read(|tx| {
                Ok(tx
                    .prepare(
                        "SELECT tbl_name, upper(sql) FROM sqlite_schema \
                         WHERE type = 'trigger' AND sql LIKE '%INTO backup_state%'",
                    )?
                    .query_map([], |row| Ok((row.get(0)?, row.get::<_, String>(1)?)))?
                    .collect::<rusqlite::Result<Vec<(String, String)>>>()?
                    .into_iter()
                    .flat_map(|(table, sql)| {
                        ["INSERT", "UPDATE", "DELETE"]
                            .into_iter()
                            .filter(|write| sql.contains(&format!("AFTER {write} ON")))
                            .map(|write| (table.clone(), write.to_string()))
                            .collect::<Vec<_>>()
                    })
                    .collect())
            })
            .await
            .unwrap();
        let kept: BTreeSet<(String, String)> = tables_read(&app)
            .await
            .into_iter()
            .filter(|table| !NOT_KEPT.contains(&table.as_str()))
            .flat_map(|table| {
                ["INSERT", "UPDATE", "DELETE"].map(|write| (table.clone(), write.to_string()))
            })
            .collect();
        assert_eq!(kept, counted);
    }

    #[test]
    fn a_page_ends_once_its_items_store_the_bound() {
        let small = 10 * 1024;
        let fit = PAGE_BYTES.div_ceil(small + LINE_BYTES);
        assert_eq!(cut(vec![small; 100]), fit);
        assert_eq!(cut([] as [usize; 0]), 0);
    }

    #[test]
    fn an_item_larger_than_a_page_takes_one_of_its_own() {
        let large = 4 * PAGE_BYTES;
        assert_eq!(cut([large, 10, 10]), 1);
        assert_eq!(cut([10, large, 10]), 2);
    }

    #[test]
    fn paging_by_bytes_neither_skips_nor_repeats_an_item() {
        let mut state = 0x9e37_79b9_u64;
        let sizes: Vec<usize> = (0..5_000)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                match state % 10 {
                    0 => 2 * PAGE_BYTES + (state % 4096) as usize,
                    1 => PAGE_BYTES - LINE_BYTES,
                    _ => (state % 20_000) as usize,
                }
            })
            .collect();
        for limit in [1, 7, 100, 500] {
            let mut read = Vec::new();
            let mut after = 0;
            loop {
                let chosen: Vec<usize> = (after..sizes.len()).take(limit).collect();
                let taken = cut(chosen.iter().map(|&at| sizes[at]));
                let Some(&last) = chosen[..taken].last() else {
                    break;
                };
                let before_last: usize = chosen[..taken - 1]
                    .iter()
                    .map(|&at| sizes[at] + LINE_BYTES)
                    .sum();
                assert!(
                    before_last < PAGE_BYTES,
                    "page held {before_last} before its last"
                );
                if taken < chosen.len() {
                    assert!(before_last + sizes[last] + LINE_BYTES >= PAGE_BYTES);
                }
                read.extend_from_slice(&chosen[..taken]);
                after = last + 1;
            }
            assert_eq!(read, (0..sizes.len()).collect::<Vec<_>>());
        }
    }
}
