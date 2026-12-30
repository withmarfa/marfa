use super::bases::{Generation, PutBack};
use super::disk::named_as;
use super::{
    Directory, Folder, Rows, WalkRoute, carries_frontmatter, device, document, identity, in_state,
    joined, landing, line_of, outside_reason, state, writers,
};
use std::collections::HashMap;
use std::path::Path;

use serde::Serialize;

use crate::Result;
use crate::directory::{Mode, OFlags};

/// A file a directory keeps under a reserved name because a program might still write to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KeptFile {
    /// The file's path in the directory.
    pub path: String,
    /// The path Marfa replaced or removed the file at.
    pub from: String,
    /// What the last look found: `open` where a program holds the file open for writing, `unknown` where Marfa cannot tell, `none` where it has not looked since it set the file aside.
    pub writers: &'static str,
    /// The day, in UTC, Marfa deletes the file if it is still unchanged, where it cannot tell whether a program writes to it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
    pub reason: String,
    /// A file a stopped discard left that `discard_kept` does not delete: it stays listed until Marfa proves it gone or `forget_kept` clears its record.
    pub stopped_discard: bool,
    /// Its record names a place outside the folder, so Marfa and `discard_kept` leave it and its record as they are.
    #[serde(skip)]
    pub outside: bool,
}

/// What discarding the kept files did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct KeptDiscarded {
    /// The files deleted, each unchanged since Marfa set it aside.
    pub discarded: Vec<String>,
    /// The paths a file a program wrote to went back to instead of being deleted, and those Marfa kept such a file beside.
    pub put_back: Vec<String>,
    /// The files still kept, where Marfa could not reach them.
    pub kept: Vec<KeptFile>,
}

/// What forgetting the records of stopped discards did. No file is deleted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct KeptForgotten {
    /// The paths whose record is cleared.
    pub forgotten: Vec<String>,
    /// The paths whose record stays, each with why.
    pub not_forgotten: Vec<NotForgotten>,
}

/// A path `forget_kept` left as it was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NotForgotten {
    pub path: String,
    /// Why, as a clause.
    pub reason: String,
}

fn until(retained: &landing::Retained) -> String {
    i64::try_from(retained.since.saturating_add(landing::RETAINED_FOR))
        .ok()
        .and_then(|until| jiff::Timestamp::from_second(until).ok())
        .map(|until| until.strftime("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

fn kept_file(row: &state::Retained) -> KeptFile {
    let retained = &row.retained;
    let from = joined(&row.dir, &retained.target);
    let path = joined(&row.aside, &retained.kept);
    if row.outside() {
        return KeptFile {
            reason: outside_reason(&path, &from),
            path,
            from,
            writers: "none",
            until: None,
            stopped_discard: false,
            outside: true,
        };
    }
    KeptFile {
        path,
        writers: match retained.writers {
            Some(writers::Writers::Open) => "open",
            Some(writers::Writers::Unknown) => "unknown",
            Some(writers::Writers::None) | None => "none",
        },
        until: (retained.writers == Some(writers::Writers::Unknown)).then(|| until(retained)),
        reason: retained_reason(&from, retained),
        from,
        stopped_discard: false,
        outside: false,
    }
}

pub(super) const UNREAD: &str = "Marfa could not read its record";

fn unread_file(row: &state::Unread) -> KeptFile {
    let path = joined(&row.aside, &row.kept);
    KeptFile {
        reason: if row.outside {
            outside_reason(&path, &row.from)
        } else {
            UNREAD.into()
        },
        path,
        from: row.from.clone(),
        writers: "unknown",
        until: None,
        stopped_discard: false,
        outside: row.outside,
    }
}

const UNREAD_MARK: &str = "Marfa could not read its record of discarding this file. Delete the file when it is not needed; then `marfa folders kept <DIR> --forget <PATH>` clears the record";
const UNREAD_MARK_EMPTY: &str = "Marfa could not read its record of discarding a file it set aside under this name, and no file is at this path now; `marfa folders kept <DIR> --forget <PATH>` clears the record";

fn unread_mark_unseen(error: &std::io::Error) -> String {
    format!(
        "Marfa could not read its record of discarding a file it set aside under this name, and it cannot read the directory this path is in ({error}), so it cannot tell whether a file is here. Once Marfa can read that directory, `marfa folders kept <DIR> --forget <PATH>` clears the record if no file is here"
    )
}

fn unread_aside_reason(error: &std::io::Error) -> String {
    format!(
        "Marfa stopped as it discarded a file it set aside under this name, and it cannot read the directory it set the file aside in ({error}), so it cannot tell whether that file is gone. Marfa looks again once it can read that directory; until then `marfa folders kept <DIR> --forget <PATH>` cannot clear the record"
    )
}
const ASIDE_GONE: &str = "the directory Marfa set it aside in is no longer at its path";
const ASIDE_REPLACED: &str = "another directory now has the name of the one Marfa set it aside in";
const ASIDE_UNTOLD: &str = "no file is at this path, and Marfa cannot tell whether this directory is the one it set the file aside in";

fn unproved_reason(why: &str) -> String {
    format!(
        "Marfa stopped as it discarded a file it set aside under this name, and {why}, so it cannot tell whether that file is gone. Delete the file wherever it is when it is not needed; then `marfa folders kept <DIR> --forget <PATH>` clears the record"
    )
}

// Where a discard mark's private file is, as far as Marfa can prove it.
enum MarkAt {
    Found(Directory),
    Gone,
    Unproved(&'static str),
    Unread(std::io::Error),
}

// A symbolic link at a directory's path is never followed, so it too means the directory is not there.
fn not_at_its_path(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
    ) || super::is_loop(error)
}

fn left_reason(left: &str) -> String {
    format!(
        "{left}, so it stays under this name until Marfa can put it back; delete it when it is not needed"
    )
}

fn left_without_record(left: &str) -> String {
    format!(
        "{left}, so it stays under this name; Marfa will not put it back, so keep it or delete it"
    )
}

pub(super) fn retained_reason(path: &str, retained: &landing::Retained) -> String {
    if retained.chosen() {
        return format!(
            "it holds the text {path} had before the file took its item's text, and Marfa keeps it until you discard it"
        );
    }
    let set_aside =
        format!("Marfa replaced or removed {path} and set the file it held aside under this name");
    match retained.writers {
        Some(writers::Writers::Open) => format!(
            "{set_aside}, because a program still holds it open for writing. If the program writes to it, Marfa puts it back; once the program closes it unchanged, Marfa deletes it"
        ),
        Some(writers::Writers::Unknown) => {
            let until = until(retained);
            format!(
                "{set_aside}, because Marfa cannot tell whether a program still writes to it. If it changes, Marfa puts it back; unchanged, Marfa deletes it on {until}"
            )
        }
        Some(writers::Writers::None) | None => {
            format!("{set_aside} until it looks again at whether a program still writes to it")
        }
    }
}

// Lets go of a kept file whose directory left the folder, once it is as old as Marfa keeps one.
fn forget_unreached(conn: &rusqlite::Connection, row: &state::Retained, now: u64) -> Result<()> {
    if now < row.retained.since.saturating_add(landing::RETAINED_FOR) {
        return Ok(());
    }
    let from = joined(&row.dir, &row.retained.target);
    let kept = match row.retained.chosen() {
        true => format!("Marfa kept the text {from} had"),
        false => format!("Marfa set {from} aside while a program might still write to it"),
    };
    let tx = conn.unchecked_transaction()?;
    state::put_kept(
        &tx,
        &joined(&row.aside, &row.retained.kept),
        &format!(
            "{kept}, and its directory is no longer in the folder; the file stays under this name wherever the directory now is"
        ),
    )?;
    state::clear_retained(&tx, &row.retained.id)?;
    tx.commit()?;
    Ok(())
}

// Each kept file in a batch stays open until the census, under launchd's default limit of 256.
const SETTLED_AT_ONCE: usize = 64;

fn settle_retained_row(
    conn: &rusqlite::Connection,
    row: &state::Retained,
    (dir, aside, file): (&Directory, &Directory, &std::fs::File),
    (writers, now): (writers::Writers, u64),
    root_device: Option<u64>,
    census: &writers::Census,
) -> Result<RowSettled> {
    let rows = Rows {
        conn,
        dir: row.dir.clone(),
        dir_at: row.dir_at,
        aside: row.aside.clone(),
        aside_at: row.aside_at,
        follow: None,
    };
    let guard = landing::Guard {
        aside,
        ledger: &rows,
        beside: !in_state(&row.dir),
        writers: census,
    };
    let retained = remounted_retained(row, dir, root_device);
    let settled = match landing::settle_retained(dir, guard, &retained, file, writers, now) {
        Ok(settled) => settled,
        Err(error) => {
            state::put_kept(
                conn,
                &joined(&row.aside, &retained.kept),
                &format!(
                    "Marfa set {} aside while a program might still write to it, and could not look at it again: {error}",
                    joined(&row.dir, &retained.target)
                ),
            )?;
            return Ok(RowSettled::Kept);
        }
    };
    match settled {
        landing::Settled::Kept(kept) => {
            let looked = landing::Retained {
                read: landing::Object {
                    length: kept.read.length,
                    modified: kept.read.modified,
                    ..row.retained.read.clone()
                },
                changed: kept.changed,
                writers: kept.writers,
                ..row.retained.clone()
            };
            if looked != row.retained {
                state::set_retained(
                    conn,
                    &state::Retained {
                        retained: looked,
                        ..row.clone()
                    },
                )?;
            }
            Ok(RowSettled::Kept)
        }
        landing::Settled::Left => Ok(RowSettled::Kept),
        landing::Settled::PutBack { metadata } => {
            let path = joined(&row.dir, &retained.target);
            landing::stop_if_asked(Path::new(&retained.target), "crash-after-put-back");
            bind_put_back(conn, row, &path, file, &metadata)?;
            Ok(RowSettled::Back)
        }
        landing::Settled::Restored => {
            state::clear_retained(conn, &retained.id)?;
            Ok(RowSettled::Back)
        }
        landing::Settled::Discarded => {
            state::clear_retained(conn, &retained.id)?;
            Ok(RowSettled::Discarded)
        }
        landing::Settled::Beside(at) => {
            state::clear_retained(conn, &retained.id)?;
            if landing::is_reserved(&at) {
                return Ok(RowSettled::Stayed);
            }
            Ok(RowSettled::Beside(joined(&row.dir, &at.to_string_lossy())))
        }
        landing::Settled::Gone => {
            if settle_vanished(conn, row, dir, &retained)? {
                return Ok(RowSettled::Back);
            }
            Ok(RowSettled::Gone)
        }
    }
}

fn bind_put_back(
    conn: &rusqlite::Connection,
    row: &state::Retained,
    path: &str,
    file: &std::fs::File,
    metadata: &std::fs::Metadata,
) -> Result<()> {
    let put = put_back_read(path, file);
    let tx = conn.unchecked_transaction()?;
    if let Some(bound) = state::bound_at(&tx, path)? {
        state::bind(
            &tx,
            &put_back(
                state::Bound {
                    identity: identity::of(metadata).map(|found| found.key()),
                    ..bound
                },
                row.base.as_ref(),
                put,
            ),
        )?;
    }
    state::forget_stat(&tx, path)?;
    state::clear_retained(&tx, &row.retained.id)?;
    tx.commit()?;
    Ok(())
}

// A row whose kept file left its name, as a stop between a put-back and its binding leaves it. Answers whether the path's binding changed.
fn settle_vanished(
    conn: &rusqlite::Connection,
    row: &state::Retained,
    dir: &Directory,
    retained: &landing::Retained,
) -> Result<bool> {
    let path = joined(&row.dir, &retained.target);
    let metadata = match retained
        .ours
        .as_ref()
        .map(|ours| at_target(dir, retained, ours))
    {
        Some(At::PutBack(file, metadata)) => {
            bind_put_back(conn, row, &path, &file, &metadata)?;
            return Ok(true);
        }
        Some(At::Other(metadata)) => metadata,
        Some(At::Ours | At::Nothing) | None => {
            state::clear_retained(conn, &retained.id)?;
            return Ok(false);
        }
    };
    // folder-files/write-retained-put-back-unproven: the move-out base goes only with a file proven to be the put-back.
    let tx = conn.unchecked_transaction()?;
    let found = identity::of(&metadata).map(|found| found.key());
    if let Some(mut bound) = state::bound_at(&tx, &path)? {
        // A scan settles retained rows before its walk, so a file it already took cannot be a put-back stopped after its swap.
        let taken =
            found.is_some() && bound.identity == found && bound.content_hash != state::UNTAKEN;
        if taken {
            state::clear_retained(&tx, &retained.id)?;
            tx.commit()?;
            return Ok(false);
        }
        bound.identity = found;
        bound.content_hash = state::UNTAKEN.into();
        bound.held = Some(super::Hold::BaseUnproven);
        state::bind(&tx, &bound)?;
    }
    state::forget_stat(&tx, &path)?;
    state::clear_retained(&tx, &retained.id)?;
    tx.commit()?;
    Ok(true)
}

enum At {
    PutBack(std::fs::File, std::fs::Metadata),
    Ours,
    Other(std::fs::Metadata),
    Nothing,
}

fn at_target(dir: &Directory, retained: &landing::Retained, ours: &landing::Object) -> At {
    let Ok(file) = dir.open_file(Path::new(&retained.target), OFlags::RDONLY, Mode::empty()) else {
        return At::Nothing;
    };
    let Ok(metadata) = file.metadata() else {
        return At::Nothing;
    };
    // A new file can land on a freed inode, so the birth time must match too.
    let is = |object: &landing::Object| {
        landing::identity(&metadata) == (object.device, object.inode)
            && object.born.is_some()
            && identity::born(&metadata) == object.born
    };
    if is(&retained.read) {
        At::PutBack(file, metadata)
    } else if is(ours) {
        At::Ours
    } else {
        At::Other(metadata)
    }
}

/// What a file moved back holds: its bytes' hash, and its version line where it is a document that carries one.
struct PutBackRead {
    hash: Option<String>,
    line: Option<i64>,
}

fn put_back_read(path: &str, file: &std::fs::File) -> PutBackRead {
    use std::io::{Read, Seek};
    let mut file = file;
    let mut bytes = Vec::new();
    let read = file
        .seek(std::io::SeekFrom::Start(0))
        .and_then(|_| file.read_to_end(&mut bytes));
    if read.is_err() {
        return PutBackRead {
            hash: None,
            line: None,
        };
    }
    let line = carries_frontmatter(Path::new(path))
        .then(|| std::str::from_utf8(&bytes).ok())
        .flatten()
        .and_then(|text| line_of(&document::read(text).front));
    PutBackRead {
        hash: Some(state::hash(&bytes)),
        line,
    }
}

/// The binding of a file moved back from `base`, so the save it holds is sent on what its buffer was read from.
fn put_back(mut bound: state::Bound, base: Option<&Generation>, put: PutBackRead) -> state::Bound {
    if put.hash.as_deref() == Some(bound.content_hash.as_str()) {
        return bound;
    }
    bound.content_hash = state::UNTAKEN.into();
    // folder-files/write-retained-put-back-version: a version line maps through the record.
    if put.line.is_some() {
        return bound;
    }
    match bound.bases.put_back_from(base) {
        PutBack::From(base) => bound.bases.add_put_back(*base),
        PutBack::Waiting => {}
        PutBack::Unknown => bound.held = Some(super::Hold::BaseUnproven),
    }
    bound
}

enum RowSettled {
    Kept,
    Discarded,
    Back,
    Beside(String),
    Stayed,
    Gone,
}

fn remounted_retained(
    row: &state::Retained,
    dir: &Directory,
    root_device: Option<u64>,
) -> landing::Retained {
    let mut retained = row.retained.clone();
    let recorded = row.dir_at.0;
    if root_device == Some(recorded) {
        return retained;
    }
    let Ok(now) = dir.metadata().map(|found| landing::identity(&found).0) else {
        return retained;
    };
    for object in std::iter::once(&mut retained.read).chain(retained.ours.as_mut()) {
        if object.device == recorded {
            object.device = now;
        }
    }
    retained
}

impl Folder {
    pub(super) fn retains(&self) -> Result<bool> {
        state::any_retained(&*self.core.conn()?)
    }

    /// The files the directory at `root` keeps, read from its store without claiming it, so it answers beside a running watch.
    pub fn kept_of(root: impl AsRef<Path>) -> Result<Vec<KeptFile>> {
        Folder::reading(root.as_ref())?.kept_files()
    }

    /// The files this folder keeps because a program might still write to them, in path order.
    pub fn kept_files(&self) -> Result<Vec<KeptFile>> {
        let conn = self.core.conn()?;
        let mut moved: std::collections::HashMap<
            String,
            Vec<(String, state::Discarding, Option<String>)>,
        > = std::collections::HashMap::new();
        let mut files = Vec::new();
        for (path, mark) in state::discarding(&conn)? {
            if state::mark_outside(&path, mark.as_ref()) {
                let from = mark.map(|mark| mark.from).unwrap_or_default();
                files.push(KeptFile {
                    reason: outside_reason(&path, &from),
                    path,
                    from,
                    writers: "unknown",
                    until: None,
                    stopped_discard: true,
                    outside: true,
                });
                continue;
            }
            match mark {
                Some(mark) => match self.discard_mark(&mark) {
                    MarkAt::Gone => {}
                    MarkAt::Found(_) => {
                        moved
                            .entry(mark.id.clone())
                            .or_default()
                            .push((path, mark, None));
                    }
                    MarkAt::Unread(error) => {
                        moved.entry(mark.id.clone()).or_default().push((
                            path,
                            mark,
                            Some(unread_aside_reason(&error)),
                        ));
                    }
                    MarkAt::Unproved(why) => files.push(KeptFile {
                        path,
                        from: mark.from,
                        writers: "unknown",
                        until: None,
                        reason: unproved_reason(why),
                        stopped_discard: true,
                        outside: false,
                    }),
                },
                None => {
                    let reason = match self.mark_found(&path) {
                        Ok(false) => UNREAD_MARK_EMPTY.to_string(),
                        Ok(true) => UNREAD_MARK.to_string(),
                        Err(error) => unread_mark_unseen(&error),
                    };
                    files.push(KeptFile {
                        path,
                        from: String::new(),
                        writers: "unknown",
                        until: None,
                        reason,
                        stopped_discard: true,
                        outside: false,
                    });
                }
            }
        }
        let mut recorded = std::collections::HashSet::new();
        for row in state::retained(&conn)? {
            let (id, mut file) = match &row {
                Ok(row) => (&row.retained.id, kept_file(row)),
                Err(row) => (&row.id, unread_file(row)),
            };
            recorded.insert(id.clone());
            let first = moved
                .get_mut(id)
                .and_then(|marks| (!marks.is_empty()).then(|| marks.remove(0)));
            if let Some((path, mark, unread)) = first {
                file.path = path;
                file.stopped_discard = unread.is_some() || mark.left.is_some();
                if let Some(reason) = unread.or_else(|| mark.left.as_deref().map(left_reason)) {
                    file.reason = reason;
                }
            }
            files.push(file);
        }
        for (id, marks) in moved {
            let has_record = recorded.contains(&id);
            files.extend(marks.into_iter().map(|(path, mark, unread)| KeptFile {
                path,
                reason: unread.unwrap_or_else(|| {
                    let left = mark
                        .left
                        .as_deref()
                        .unwrap_or("Marfa stopped as it discarded it");
                    if has_record {
                        left_reason(left)
                    } else {
                        left_without_record(left)
                    }
                }),
                from: mark.from,
                writers: "unknown",
                until: None,
                stopped_discard: true,
                outside: false,
            }));
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }

    /// Deletes each kept file that is unchanged since Marfa set it aside, whatever programs hold it. One a program wrote to goes back to its path.
    pub fn discard_kept(&self) -> Result<KeptDiscarded> {
        let mut done = KeptDiscarded::default();
        for (row, settled) in self.settle_retained_as(true)? {
            match settled {
                RowSettled::Discarded => done.discarded.push(row.path),
                RowSettled::Back => done.put_back.push(row.from),
                RowSettled::Beside(at) => done.put_back.push(at),
                RowSettled::Stayed => done.kept.push(KeptFile {
                    reason: format!(
                        "a program wrote to it, and Marfa could not put it back at or beside {}, so it stays under this name; move it back yourself",
                        row.from
                    ),
                    ..row
                }),
                RowSettled::Gone | RowSettled::Kept => {}
            }
        }
        done.kept.extend(self.kept_files()?);
        done.kept.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(done)
    }

    // `walked` is from a walk of every directory: one that left any out or stopped short proves no text gone.
    pub(super) fn forget_unwalked(&self, walked: &[(WalkRoute, String)]) -> Result<()> {
        let conn = self.core.conn()?;
        let now = landing::seconds(crate::clock::system_time());
        for row in state::retained(&conn)?.into_iter().flatten() {
            let found = |(_, path): &(WalkRoute, String)| named_as(path, &row.retained.kept);
            let gone = || {
                let place = self.displaced_dir(&row.dir, row.dir_at);
                place.is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
            };
            if row.retained.chosen() && !walked.iter().any(found) && gone() {
                forget_unreached(&conn, &row, now)?;
            }
        }
        Ok(())
    }

    /// Each file is opened before the look, which then sees every program that opened it before.
    pub(super) fn settle_retained(&self) -> Result<()> {
        self.settle_retained_as(false).map(|_| ())
    }

    fn settle_retained_as(&self, discard: bool) -> Result<Vec<(KeptFile, RowSettled)>> {
        let conn = self.core.conn()?;
        self.settle_discarding(&conn)?;
        let rows = state::retained(&conn)?;
        let mut waiting = false;
        let mut back = false;
        let mut looked = Vec::new();
        if !rows.is_empty() {
            let root_device = device(&self.root_dir);
            let now = landing::seconds(crate::clock::system_time());
            for batch in rows.chunks(SETTLED_AT_ONCE) {
                let mut opened = Vec::with_capacity(batch.len());
                let mut places = HashMap::new();
                for row in batch {
                    match row {
                        Ok(row) if row.outside() => {
                            let file = kept_file(row);
                            state::put_kept(&conn, &file.path, &file.reason)?;
                        }
                        Err(row) if row.outside => {
                            let file = unread_file(row);
                            state::put_kept(&conn, &file.path, &file.reason)?;
                        }
                        Ok(row) => {
                            if let Some(open) = self.retained_open(&conn, row, now, &mut places)?
                                && (discard || !row.retained.chosen())
                            {
                                opened.push((row, open));
                            }
                        }
                        Err(row) if discard => {
                            let settled = self.discard_unread(&conn, row)?;
                            looked.push((unread_file(row), settled));
                        }
                        Err(_) => {}
                    }
                }
                if !discard {
                    self.writers.fresh();
                }
                for (row, (dir, aside, file)) in opened {
                    let writers = if discard {
                        writers::Writers::None
                    } else {
                        self.writers.of(&file)
                    };
                    let settled = settle_retained_row(
                        &conn,
                        row,
                        (&dir, &aside, &file),
                        (writers, now),
                        root_device,
                        &self.writers,
                    )?;
                    match settled {
                        RowSettled::Kept => waiting |= writers == writers::Writers::Open,
                        RowSettled::Back => back = true,
                        RowSettled::Discarded
                        | RowSettled::Beside(_)
                        | RowSettled::Stayed
                        | RowSettled::Gone => {}
                    }
                    looked.push((kept_file(row), settled));
                }
            }
        }
        if !discard {
            self.writer_wait
                .store(waiting, std::sync::atomic::Ordering::Relaxed);
        }
        if back {
            self.forget_inventory();
        }
        Ok(looked)
    }

    // folder-files/write-retained-discard-proved-gone
    fn discard_mark(&self, mark: &state::Discarding) -> MarkAt {
        let aside = match self.place_dir(&mark.aside) {
            Ok(aside) => aside,
            Err(error) if not_at_its_path(&error) => return MarkAt::Unproved(ASIDE_GONE),
            Err(error) => return MarkAt::Unread(error),
        };
        if let Some(at) = mark.aside_at {
            match aside.metadata() {
                Ok(found)
                    if super::same_directory(
                        landing::identity(&found),
                        at,
                        device(&self.root_dir),
                    ) => {}
                Ok(_) => return MarkAt::Unproved(ASIDE_REPLACED),
                Err(error) => return MarkAt::Unread(error),
            }
        }
        match aside.entry_kind(Path::new(&mark.private)) {
            Ok(_) => MarkAt::Found(aside),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => match mark.aside_at {
                Some(_) => MarkAt::Gone,
                None => MarkAt::Unproved(ASIDE_UNTOLD),
            },
            Err(error) => MarkAt::Unread(error),
        }
    }

    // Whether anything is at a mark's path in whatever directory has the name now; a directory not at its path holds nothing.
    fn mark_found(&self, path: &str) -> std::io::Result<bool> {
        let path = Path::new(path);
        let (Some(place), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "it names no file",
            ));
        };
        let aside = match self.place_dir(&place.to_string_lossy()) {
            Ok(aside) => aside,
            Err(error) if not_at_its_path(&error) => return Ok(false),
            Err(error) => return Err(error),
        };
        match aside.entry_kind(Path::new(name)) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Clears the named records of stopped discards that `kept_files` lists, readable or not, and deletes no file.
    /// A path is refused, with why, unless it names such a record and nothing is at it now.
    pub fn forget_kept(&self, paths: &[String]) -> Result<KeptForgotten> {
        self.refuse_if_gone()?;
        let conn = self.core.conn()?;
        let marks: HashMap<String, bool> = state::discarding(&conn)?
            .into_iter()
            .map(|(path, mark)| {
                let outside = state::mark_outside(&path, mark.as_ref());
                (path, outside)
            })
            .collect();
        let rows: std::collections::HashSet<String> = state::retained(&conn)?
            .into_iter()
            .map(|row| match row {
                Ok(row) => joined(&row.aside, &row.retained.kept),
                Err(row) => joined(&row.aside, &row.kept),
            })
            .collect();
        let mut done = KeptForgotten::default();
        let mut named = std::collections::HashSet::new();
        for path in paths {
            if !named.insert(path.as_str()) {
                continue;
            }
            let refused = |reason: String| NotForgotten {
                path: path.clone(),
                reason,
            };
            let Some(&outside) = marks.get(path) else {
                done.not_forgotten.push(refused(if rows.contains(path) {
                    "it is a file Marfa keeps, not the record of a stopped discard; `marfa folders kept <DIR> --discard` deletes it".into()
                } else {
                    "it names no record of a stopped discard; `marfa folders kept <DIR>` lists them".into()
                }));
                continue;
            };
            if outside {
                done.not_forgotten.push(refused(
                    "it names a place outside the folder, and Marfa does not open, change or delete files outside the folder".into(),
                ));
                continue;
            }
            match self.mark_found(path) {
                Ok(false) => {
                    state::clear_discarding_at(&conn, path)?;
                    done.forgotten.push(path.clone());
                }
                Ok(true) => done.not_forgotten.push(refused(
                    "a file is at this path; delete it when it is not needed, then forget its record".into(),
                )),
                Err(error) => done.not_forgotten.push(refused(format!(
                    "Marfa cannot read the directory this path is in ({error}), so it cannot tell whether a file is here; it forgets the record once it can read the directory and no file is here"
                ))),
            }
        }
        Ok(done)
    }

    fn settle_discarding(&self, conn: &rusqlite::Connection) -> Result<()> {
        let marks = state::discarding(conn)?;
        if marks.is_empty() {
            return Ok(());
        }
        let rows: std::collections::HashSet<String> = state::retained(conn)?
            .into_iter()
            .map(|row| match row {
                Ok(row) => row.retained.id,
                Err(row) => row.id,
            })
            .collect();
        for (path, mark) in marks {
            if state::mark_outside(&path, mark.as_ref()) {
                let from = mark.map(|mark| mark.from).unwrap_or_default();
                state::put_kept(conn, &path, &outside_reason(&path, &from))?;
                continue;
            }
            let Some(mark) = mark else { continue };
            let aside = match self.discard_mark(&mark) {
                MarkAt::Found(aside) => aside,
                MarkAt::Gone => {
                    state::clear_discarding_at(conn, &path)?;
                    continue;
                }
                MarkAt::Unproved(_) | MarkAt::Unread(_) => continue,
            };
            let private = Path::new(&mark.private);
            if !rows.contains(&mark.id) {
                continue;
            }
            match landing::rename_new_at(&aside, private, &aside, Path::new(&mark.kept)) {
                Ok(()) => state::clear_discarding_at(conn, &path)?,
                Err(error)
                    if error.kind() == std::io::ErrorKind::AlreadyExists && mark.left.is_none() =>
                {
                    state::set_discarding(
                        conn,
                        &state::Discarding {
                            left: Some(
                                "Marfa stopped as it discarded it, and another file took the name it was kept under".into(),
                            ),
                            ..mark
                        },
                    )?;
                }
                Err(_) => {}
            }
        }
        Ok(())
    }

    /// Deletes the file of a row that does not read, only where its bytes are still the ones the row says were set aside: anything else may be what a program wrote.
    fn discard_unread(
        &self,
        conn: &rusqlite::Connection,
        row: &state::Unread,
    ) -> Result<RowSettled> {
        let aside = match self.place_dir(&row.aside) {
            Ok(aside) => aside,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                state::clear_retained(conn, &row.id)?;
                return Ok(RowSettled::Gone);
            }
            Err(_) => return Ok(RowSettled::Kept),
        };
        let unchanged = match aside.read(Path::new(&row.kept)) {
            Ok(bytes) => row
                .hash
                .as_deref()
                .is_some_and(|hash| state::hash(&bytes) == hash),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                state::clear_retained(conn, &row.id)?;
                return Ok(RowSettled::Gone);
            }
            Err(_) => false,
        };
        if !unchanged {
            return Ok(RowSettled::Kept);
        }
        let aside_at = aside.metadata().ok().map(|found| landing::identity(&found));
        let name = Path::new(&row.kept);
        let still = |private: &Path| {
            Ok(aside
                .read(private)
                .is_ok_and(|bytes| row.hash.as_deref() == Some(state::hash(&bytes).as_str())))
        };
        let mark = |private: &Path, mark: landing::Mark<'_>| {
            let discarding = state::Discarding {
                id: row.id.clone(),
                aside: row.aside.clone(),
                kept: row.kept.clone(),
                private: private.to_string_lossy().into_owned(),
                from: row.from.clone(),
                left: None,
                aside_at,
            };
            state::mark_discarding(conn, discarding, mark)
                .map_err(|error| std::io::Error::other(error.to_string()))
        };
        let settled = match landing::discard_checked(&aside, name, None, still, mark) {
            Ok(landing::Discard::Removed) => RowSettled::Discarded,
            Ok(landing::Discard::Absent) => RowSettled::Gone,
            Ok(landing::Discard::Changed | landing::Discard::Left) | Err(_) => {
                return Ok(RowSettled::Kept);
            }
        };
        state::clear_retained(conn, &row.id)?;
        Ok(settled)
    }

    #[allow(clippy::type_complexity)]
    fn retained_open(
        &self,
        conn: &rusqlite::Connection,
        row: &state::Retained,
        now: u64,
        places: &mut HashMap<(String, (u64, u64)), Directory>,
    ) -> Result<Option<(Directory, Directory, std::fs::File)>> {
        let retained = &row.retained;
        let mut place = |name: &str, at: (u64, u64)| match places.get(&(name.to_owned(), at)) {
            Some(directory) => Ok(directory.clone()),
            None => {
                let directory = self.displaced_dir(name, at)?;
                places.insert((name.to_owned(), at), directory.clone());
                Ok::<_, std::io::Error>(directory)
            }
        };
        let found =
            place(&row.dir, row.dir_at).and_then(|dir| Ok((dir, place(&row.aside, row.aside_at)?)));
        let (dir, aside) = match found {
            Ok(places) => places,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // Only a walk tells where a chosen text's directory was moved to.
                if !retained.chosen() {
                    forget_unreached(conn, row, now)?;
                }
                return Ok(None);
            }
            Err(_) => return Ok(None),
        };
        match aside.open_file(Path::new(&retained.kept), OFlags::RDONLY, Mode::empty()) {
            Ok(file) => Ok(Some((dir, aside, file))),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidInput
                ) =>
            {
                let remounted = remounted_retained(row, &dir, device(&self.root_dir));
                if settle_vanished(conn, row, &dir, &remounted)? {
                    self.forget_inventory();
                }
                Ok(None)
            }
            Err(_) => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(debug_assertions)]
    use std::io::Write;
    use std::path::Path;

    #[cfg(debug_assertions)]
    use super::super::state;
    use super::super::test_support::{changed_elsewhere, landed, scanned_folder};
    use super::super::{Folder, landing};

    fn reserved_in(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| landing::is_reserved(Path::new(name)))
            .collect()
    }

    fn changed_on_the_server(dir: &Path, folder: &Folder) -> String {
        std::fs::create_dir(dir.join("Notes")).unwrap();
        std::fs::write(dir.join("Notes/Plan.md"), "as it was\n").unwrap();
        assert_eq!(folder.scan().unwrap().created, 1);
        let id = landed(folder, "Notes/Plan.md");
        folder.pull().unwrap();
        changed_elsewhere(folder, &id, "changed elsewhere\n");
        id
    }

    fn holds(dir: &Path, text: &str) -> bool {
        std::fs::read_to_string(dir.join("Notes/Plan.md"))
            .unwrap()
            .contains(text)
    }

    #[test]
    fn a_file_a_program_holds_open_for_writing_is_written_once_it_closes() {
        let (dir, folder) = scanned_folder();
        let root = dir.path().canonicalize().unwrap();
        changed_on_the_server(&root, &folder);
        let writer = std::fs::OpenOptions::new()
            .append(true)
            .open(root.join("Notes/Plan.md"))
            .unwrap();

        let report = folder.pull().unwrap();
        assert_eq!(report.busy, 1, "{report:?}");
        assert!(!holds(&root, "changed elsewhere"));
        assert!(reserved_in(&root.join("Notes")).is_empty());

        // The witness: the same pull, with the program gone, writes it.
        drop(writer);
        let report = folder.pull().unwrap();
        assert_eq!(report.busy, 0, "{report:?}");
        assert!(holds(&root, "changed elsewhere"));
        assert!(reserved_in(&root.join("Notes")).is_empty());
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_file_kept_where_writers_are_unknown_is_listed_until_the_owner_discards_it() {
        let (dir, folder) = scanned_folder();
        let root = dir.path().canonicalize().unwrap();
        changed_on_the_server(&root, &folder);
        {
            let _unknown = crate::fault::fail_on_this_thread("writers-unknown");
            folder.pull().unwrap();
            folder.scan().unwrap();
        }
        assert!(holds(&root, "changed elsewhere"));
        let reserved = reserved_in(&root.join("Notes"));
        assert_eq!(reserved.len(), 1);
        let kept = Folder::kept_of(&root).unwrap();
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(kept[0].path, format!("Notes/{}", reserved[0]));
        assert_eq!(kept[0].from, "Notes/Plan.md");
        assert_eq!(kept[0].writers, "unknown");
        assert!(kept[0].until.is_some());
        let status = Folder::status_of(&root).unwrap();
        assert!(
            status.files.iter().any(|file| file.path == kept[0].path),
            "{status:?}"
        );

        let done = folder.discard_kept().unwrap();
        assert_eq!(done.discarded, vec![kept[0].path.clone()]);
        assert!(done.put_back.is_empty() && done.kept.is_empty(), "{done:?}");
        assert!(reserved_in(&root.join("Notes")).is_empty());
        assert!(folder.kept_files().unwrap().is_empty());
        assert!(holds(&root, "changed elsewhere"));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_kept_file_whose_record_does_not_read_is_listed_and_discarded() {
        let (dir, folder) = scanned_folder();
        let root = dir.path().canonicalize().unwrap();
        changed_on_the_server(&root, &folder);
        {
            let _unknown = crate::fault::fail_on_this_thread("writers-unknown");
            folder.pull().unwrap();
        }
        let reserved = reserved_in(&root.join("Notes"));
        assert_eq!(reserved.len(), 1);
        let path = format!("Notes/{}", reserved[0]);
        // The witness: while its record reads, it is listed.
        assert_eq!(folder.kept_files().unwrap()[0].path, path);
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                "UPDATE meta SET value = json_set(value, '$.retained.since', 'soon') WHERE key LIKE 'folder_retained:%'",
                [],
            )
            .unwrap();

        folder.scan().unwrap();
        let kept = Folder::kept_of(&root).unwrap();
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(kept[0].path, path);
        assert_eq!(kept[0].from, "Notes/Plan.md");
        assert_eq!(kept[0].reason, "Marfa could not read its record");
        assert_eq!(reserved_in(&root.join("Notes")), reserved);

        let done = folder.discard_kept().unwrap();
        assert_eq!(done.discarded, vec![path], "{done:?}");
        assert!(done.kept.is_empty(), "{done:?}");
        assert!(reserved_in(&root.join("Notes")).is_empty());
        assert!(folder.kept_files().unwrap().is_empty());
        assert!(holds(&root, "changed elsewhere"));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_kept_file_whose_metadata_alone_changed_stays_kept_and_is_discarded() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, folder) = scanned_folder();
        let root = dir.path().canonicalize().unwrap();
        changed_on_the_server(&root, &folder);
        {
            let _unknown = crate::fault::fail_on_this_thread("writers-unknown");
            folder.pull().unwrap();
        }
        let reserved = reserved_in(&root.join("Notes"));
        assert_eq!(reserved.len(), 1);
        let kept_at = root.join("Notes").join(&reserved[0]);
        std::fs::set_permissions(&kept_at, std::fs::Permissions::from_mode(0o640)).unwrap();
        let file = std::fs::File::options().write(true).open(&kept_at).unwrap();
        file.set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1))
            .unwrap();
        drop(file);
        #[cfg(target_os = "macos")]
        xattr::set(&kept_at, "com.apple.metadata:_kMDItemUserTags", b"tag").unwrap();

        {
            let _unknown = crate::fault::fail_on_this_thread("writers-unknown");
            let report = folder.scan().unwrap();
            assert_eq!(report.updated, 0, "{report:?}");
        }
        assert!(holds(&root, "changed elsewhere"));
        assert_eq!(reserved_in(&root.join("Notes")), reserved);
        let conn = folder.core.conn().unwrap();
        let rows = state::retained(&conn).unwrap();
        let row = rows[0].as_ref().unwrap();
        let now = std::fs::metadata(&kept_at).unwrap();
        assert_eq!(row.retained.read.length, Some(now.len()));
        assert_eq!(
            row.retained.read.modified,
            Some((1, 0)),
            "the new times are recorded, so the next pass does not hash it again"
        );
        drop(conn);

        let done = folder.discard_kept().unwrap();
        assert_eq!(
            done.discarded,
            vec![format!("Notes/{}", reserved[0])],
            "{done:?}"
        );
        assert!(done.put_back.is_empty(), "{done:?}");
        assert!(holds(&root, "changed elsewhere"));
        assert!(reserved_in(&root.join("Notes")).is_empty());
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_kept_file_a_program_wrote_to_goes_back_and_is_sent_as_read_at_its_own_version() {
        for discard in [false, true] {
            let (dir, folder) = scanned_folder();
            let root = dir.path().canonicalize().unwrap();
            let id = changed_on_the_server(&root, &folder);
            {
                let _unknown = crate::fault::fail_on_this_thread("writers-unknown");
                folder.pull().unwrap();
            }
            let reserved = reserved_in(&root.join("Notes"));
            assert_eq!(reserved.len(), 1);
            let mut program = std::fs::OpenOptions::new()
                .append(true)
                .open(root.join("Notes").join(&reserved[0]))
                .unwrap();
            program.write_all(b"what the program wrote\n").unwrap();
            drop(program);

            if discard {
                let done = folder.discard_kept().unwrap();
                assert_eq!(done.put_back, vec!["Notes/Plan.md".to_string()], "{done:?}");
                assert!(done.discarded.is_empty());
            }
            let report = folder.scan().unwrap();
            assert_eq!(report.updated, 1, "discard {discard}: {report:?}");
            assert!(holds(&root, "what the program wrote"), "discard {discard}");
            assert!(reserved_in(&root.join("Notes")).is_empty());
            assert!(folder.kept_files().unwrap().is_empty());
            let bound = state::bound_at(&folder.core.conn().unwrap(), "Notes/Plan.md").unwrap();
            assert_eq!(bound.map(|bound| bound.item_id), Some(id.clone()));
            let bases: Vec<Option<i64>> = folder
                .core
                .queue()
                .unwrap()
                .into_iter()
                .filter(|write| {
                    write.kind == crate::model::WriteKind::UpdateItem
                        && write.item_id.as_deref() == Some(id.as_str())
                })
                .map(|write| write.base_version)
                .collect();
            assert_eq!(
                bases,
                vec![Some(1)],
                "discard {discard}: what the program wrote goes on the version it read"
            );
        }
    }

    #[cfg(debug_assertions)]
    fn kept_somewhere(root: &Path, text: &str) -> bool {
        std::fs::read_dir(root.join("Notes")).unwrap().any(|entry| {
            std::fs::read_to_string(entry.unwrap().path()).is_ok_and(|held| held.contains(text))
        })
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_kept_file_written_to_as_the_owner_discards_it_is_not_deleted() {
        for unread in [false, true] {
            let (dir, folder) = scanned_folder();
            let root = dir.path().canonicalize().unwrap();
            changed_on_the_server(&root, &folder);
            {
                let _unknown = crate::fault::fail_on_this_thread("writers-unknown");
                folder.pull().unwrap();
            }
            assert_eq!(reserved_in(&root.join("Notes")).len(), 1);
            if unread {
                folder
                    .core
                    .conn()
                    .unwrap()
                    .execute(
                        "UPDATE meta SET value = json_set(value, '$.retained.since', 'soon') WHERE key LIKE 'folder_retained:%'",
                        [],
                    )
                    .unwrap();
            }

            let done = {
                let _write = crate::fault::fail_on_this_thread("write-before-discard");
                folder.discard_kept().unwrap()
            };

            assert!(done.discarded.is_empty(), "unread {unread}: {done:?}");
            assert!(
                kept_somewhere(&root, "written before the discard"),
                "unread {unread}: the write was deleted"
            );
            if unread {
                assert_eq!(done.kept.len(), 1, "{done:?}");
                assert_eq!(reserved_in(&root.join("Notes")).len(), 1);
            }
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_kept_file_put_back_beside_an_edited_path_is_reported_where_it_went() {
        let (dir, folder) = scanned_folder();
        let root = dir.path().canonicalize().unwrap();
        changed_on_the_server(&root, &folder);
        {
            let _unknown = crate::fault::fail_on_this_thread("writers-unknown");
            folder.pull().unwrap();
        }
        let reserved = reserved_in(&root.join("Notes"));
        assert_eq!(reserved.len(), 1);
        let mut program = std::fs::OpenOptions::new()
            .append(true)
            .open(root.join("Notes").join(&reserved[0]))
            .unwrap();
        program.write_all(b"what the program wrote\n").unwrap();
        drop(program);
        std::fs::write(root.join("Notes/Plan.md"), "the person's edit\n").unwrap();

        let done = folder.discard_kept().unwrap();

        assert_eq!(done.put_back.len(), 1, "{done:?}");
        assert_ne!(done.put_back[0], "Notes/Plan.md", "{done:?}");
        let went = std::fs::read_to_string(root.join(&done.put_back[0])).unwrap();
        assert!(went.contains("what the program wrote"), "{done:?}");
        assert!(holds(&root, "the person's edit"));
    }

    #[cfg(debug_assertions)]
    fn kept_aside(
        unread: bool,
    ) -> (
        super::super::test_support::ScannedDir,
        Folder,
        std::path::PathBuf,
        String,
    ) {
        let (dir, folder) = scanned_folder();
        let root = dir.path().canonicalize().unwrap();
        changed_on_the_server(&root, &folder);
        {
            let _unknown = crate::fault::fail_on_this_thread("writers-unknown");
            folder.pull().unwrap();
        }
        let reserved = reserved_in(&root.join("Notes"));
        assert_eq!(reserved.len(), 1);
        if unread {
            folder
                .core
                .conn()
                .unwrap()
                .execute(
                    "UPDATE meta SET value = json_set(value, '$.retained.since', 'soon') WHERE key LIKE 'folder_retained:%'",
                    [],
                )
                .unwrap();
        }
        (dir, folder, root, format!("Notes/{}", reserved[0]))
    }

    #[cfg(debug_assertions)]
    fn listed(root: &Path, kept: &[super::KeptFile]) -> Vec<(String, bool)> {
        kept.iter()
            .map(|file| (file.path.clone(), root.join(&file.path).is_file()))
            .collect()
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_kept_file_discarded_is_gone_with_nothing_left_under_another_name() {
        for unread in [false, true] {
            let (_dir, folder, root, path) = kept_aside(unread);

            let done = folder.discard_kept().unwrap();

            assert_eq!(done.discarded, vec![path], "unread {unread}: {done:?}");
            assert!(done.kept.is_empty(), "unread {unread}: {done:?}");
            assert!(
                reserved_in(&root.join("Notes")).is_empty(),
                "unread {unread}"
            );
            assert!(folder.kept_files().unwrap().is_empty(), "unread {unread}");
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_kept_file_whose_delete_is_refused_is_listed_where_it_is() {
        for unread in [false, true] {
            let (_dir, folder, root, _) = kept_aside(unread);

            let done = {
                let _refused = crate::fault::fail_on_this_thread("discard-unlink-refused");
                folder.discard_kept().unwrap()
            };

            assert!(done.discarded.is_empty(), "unread {unread}: {done:?}");
            let kept = listed(&root, &done.kept);
            assert_eq!(kept.len(), 1, "unread {unread}: {done:?}");
            assert!(kept[0].1, "unread {unread}: {kept:?} names no file");
            assert_eq!(
                listed(&root, &Folder::kept_of(&root).unwrap()),
                kept,
                "unread {unread}"
            );
            folder.scan().unwrap();
            let after = listed(&root, &folder.kept_files().unwrap());
            assert!(
                unread || after.is_empty(),
                "unread {unread}: a pass discards it now: {after:?}"
            );
            assert!(after.iter().all(|(_, there)| *there), "{after:?}");
            assert_eq!(reserved_in(&root.join("Notes")).len(), after.len());
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_kept_file_a_discard_stopped_on_is_listed_put_back_and_keeps_what_was_written() {
        for unread in [false, true] {
            let (dir, folder, root, path) = kept_aside(unread);
            let mut program = std::fs::OpenOptions::new()
                .append(true)
                .open(root.join(&path))
                .unwrap();
            {
                let _stop = crate::fault::fail_on_this_thread("crash-after-private-rename");
                let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    folder.discard_kept()
                }));
                assert!(stopped.is_err(), "it did not stop");
            }
            drop(folder);
            program.write_all(b"written after the stop\n").unwrap();
            drop(program);

            let kept = listed(&root, &Folder::kept_of(&root).unwrap());
            assert_eq!(kept.len(), 1, "unread {unread}: {kept:?}");
            assert!(kept[0].1, "unread {unread}: {kept:?} names no file");

            let folder = Folder::open(&root, None).unwrap();
            {
                let _unknown = crate::fault::fail_on_this_thread("writers-unknown");
                folder.scan().unwrap();
            }
            let kept = listed(&root, &folder.kept_files().unwrap());
            if unread {
                assert_eq!(kept, vec![(path.clone(), true)], "unread: {kept:?}");
            }
            assert!(
                kept_somewhere(&root, "written after the stop"),
                "unread {unread}: the write was lost"
            );
            let done = folder.discard_kept().unwrap();
            assert!(done.discarded.is_empty(), "unread {unread}: {done:?}");
            assert!(
                kept_somewhere(&root, "written after the stop"),
                "unread {unread}: the write was deleted"
            );
            drop(dir);
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_kept_file_a_discard_stopped_on_stays_listed_when_another_file_takes_its_name() {
        for unread in [false, true] {
            let (_dir, folder, root, path) = kept_aside(unread);
            {
                let _stop = crate::fault::fail_on_this_thread("crash-after-private-rename");
                let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    folder.discard_kept()
                }));
                assert!(stopped.is_err(), "it did not stop");
            }
            drop(folder);
            std::fs::write(root.join(&path), "another file\n").unwrap();

            let folder = Folder::open(&root, None).unwrap();
            folder.scan().unwrap();
            folder.discard_kept().unwrap();

            let kept = listed(&root, &folder.kept_files().unwrap());
            let aside: Vec<&(String, bool)> = kept.iter().filter(|(at, _)| *at != path).collect();
            assert_eq!(aside.len(), 1, "unread {unread}: {kept:?}");
            assert!(aside[0].1, "unread {unread}: {kept:?}");
            assert!(
                std::fs::read_to_string(root.join(&aside[0].0))
                    .unwrap()
                    .contains("as it was"),
                "unread {unread}"
            );
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn every_private_file_two_stopped_discards_left_for_one_record_is_listed() {
        let (_dir, folder, root, _) = kept_aside(true);
        {
            let _stop = crate::fault::fail_on_this_thread("crash-after-private-rename");
            let stopped =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| folder.discard_kept()));
            assert!(stopped.is_err(), "it did not stop");
        }
        drop(folder);
        let folder = Folder::open(&root, None).unwrap();
        let marks = state::discarding(&folder.core.conn().unwrap()).unwrap();
        assert_eq!(marks.len(), 1, "{marks:?}");
        let first = marks[0].1.clone().unwrap();
        let second = landing::reserved("0000000000000000000000000000abcd");
        std::fs::write(root.join("Notes").join(&second), "left by a second stop\n").unwrap();
        let second = second.to_string_lossy().into_owned();
        state::set_discarding(
            &folder.core.conn().unwrap(),
            &state::Discarding {
                private: second.clone(),
                ..first.clone()
            },
        )
        .unwrap();

        let kept = listed(&root, &Folder::kept_of(&root).unwrap());

        for private in [&first.private, &second] {
            let path = format!("Notes/{private}");
            assert!(kept.contains(&(path, true)), "{private}: {kept:?}");
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_stop_during_an_immediate_discard_leaves_a_listed_record_and_the_file() {
        let (dir, folder) = scanned_folder();
        let root = dir.path().canonicalize().unwrap();
        changed_on_the_server(&root, &folder);
        {
            let _none = crate::fault::fail_on_this_thread("writers-none");
            let _stop = crate::fault::fail_on_this_thread("crash-after-private-rename");
            let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| folder.pull()));
            assert!(stopped.is_err(), "it did not stop");
        }
        drop(folder);
        let folder = Folder::open(&root, None).unwrap();
        let marks = marks(&folder);
        assert_eq!(marks.len(), 1, "{marks:?}");
        let private = marks[0].1.clone().unwrap().private;
        let path = format!("Notes/{private}");
        assert!(root.join(&path).is_file());
        let kept = folder.kept_files().unwrap();
        assert!(
            kept.iter()
                .any(|file| file.path == path && file.stopped_discard),
            "{kept:?}"
        );
    }

    #[cfg(debug_assertions)]
    fn stopped_discard(
        unread: bool,
    ) -> (
        super::super::test_support::ScannedDir,
        std::path::PathBuf,
        String,
    ) {
        let (dir, folder, root, _) = kept_aside(unread);
        {
            let _stop = crate::fault::fail_on_this_thread("crash-after-private-rename");
            let stopped =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| folder.discard_kept()));
            assert!(stopped.is_err(), "it did not stop");
        }
        drop(folder);
        let folder = Folder::open(&root, None).unwrap();
        let marks = state::discarding(&folder.core.conn().unwrap()).unwrap();
        assert_eq!(marks.len(), 1, "{marks:?}");
        let private = marks[0].1.clone().unwrap().private;
        (dir, root, private)
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_stopped_discard_says_marfa_will_put_the_file_back_only_when_a_record_can() {
        let (_dir, root, private) = stopped_discard(false);
        let path = format!("Notes/{private}");
        let folder = Folder::open(&root, None).unwrap();
        let (_, mark) = marks(&folder).remove(0);
        let mark = state::Discarding {
            left: Some("Marfa stopped as it discarded it, and another file took the name".into()),
            ..mark.unwrap()
        };
        state::set_discarding(&folder.core.conn().unwrap(), &mark).unwrap();
        assert!(listed_saying(&folder, &path, "until Marfa can put it back"));

        folder
            .core
            .conn()
            .unwrap()
            .execute("DELETE FROM meta WHERE key LIKE 'folder_retained:%'", [])
            .unwrap();
        assert!(listed_saying(
            &folder,
            &path,
            "Marfa will not put it back, so keep it or delete it"
        ));
        assert!(!listed_saying(
            &folder,
            &path,
            "until Marfa can put it back"
        ));
    }

    #[cfg(debug_assertions)]
    fn marks(folder: &Folder) -> Vec<(String, Option<state::Discarding>)> {
        state::discarding(&folder.core.conn().unwrap()).unwrap()
    }

    #[cfg(debug_assertions)]
    fn listed_saying(folder: &Folder, path: &str, said: &str) -> bool {
        folder
            .kept_files()
            .unwrap()
            .iter()
            .any(|file| file.path == path && file.reason.contains(said))
    }

    #[cfg(debug_assertions)]
    fn forgotten(folder: &Folder, path: &str) -> super::KeptForgotten {
        folder.forget_kept(&[path.to_string()]).unwrap()
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_discard_mark_whose_file_is_gone_from_its_own_directory_clears() {
        let (_dir, root, private) = stopped_discard(false);
        let folder = Folder::open(&root, None).unwrap();
        std::fs::remove_file(root.join("Notes").join(&private)).unwrap();

        folder.scan().unwrap();

        assert!(marks(&folder).is_empty());
        let path = format!("Notes/{private}");
        assert!(
            folder
                .kept_files()
                .unwrap()
                .iter()
                .all(|file| file.path != path)
        );
    }

    // The witness is `a_discard_mark_whose_file_is_gone_from_its_own_directory_clears`.
    #[cfg(debug_assertions)]
    #[test]
    fn a_discard_mark_stays_listed_while_another_directory_has_its_directorys_name() {
        let (_dir, root, private) = stopped_discard(false);
        let folder = Folder::open(&root, None).unwrap();
        let path = format!("Notes/{private}");
        assert!(listed(&root, &folder.kept_files().unwrap()).contains(&(path.clone(), true)));
        std::fs::rename(root.join("Notes"), root.join("Elsewhere")).unwrap();
        std::fs::create_dir(root.join("Notes")).unwrap();

        folder.scan().unwrap();

        assert_eq!(marks(&folder).len(), 1);
        assert!(listed_saying(
            &folder,
            &path,
            "another directory now has the name"
        ));
        assert!(listed_saying(&folder, &path, "--forget"));
        assert_eq!(
            listed(&root, &Folder::kept_of(&root).unwrap())
                .iter()
                .filter(|(at, _)| *at == path)
                .count(),
            1
        );
        let done = forgotten(&folder, &path);
        assert_eq!(done.forgotten, std::slice::from_ref(&path), "{done:?}");
        assert!(marks(&folder).is_empty());
        assert!(
            root.join("Elsewhere").join(&private).is_file(),
            "it deleted the file"
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_discard_mark_stays_listed_while_its_directory_is_gone() {
        let (_dir, root, private) = stopped_discard(false);
        let folder = Folder::open(&root, None).unwrap();
        let elsewhere = tempfile::tempdir_in(root.parent().unwrap()).unwrap();
        std::fs::rename(root.join("Notes"), elsewhere.path().join("Notes")).unwrap();

        folder.scan().unwrap();

        assert_eq!(marks(&folder).len(), 1);
        let path = format!("Notes/{private}");
        assert!(listed_saying(&folder, &path, "no longer at its path"));
        assert!(elsewhere.path().join("Notes").join(&private).is_file());
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_discard_mark_whose_directory_is_no_longer_a_directory_is_listed_and_forgotten() {
        for replaced_by in ["a link to it", "a link loop", "a file"] {
            let (_dir, root, private) = stopped_discard(false);
            let folder = Folder::open(&root, None).unwrap();
            let elsewhere = tempfile::tempdir_in(root.parent().unwrap()).unwrap();
            std::fs::rename(root.join("Notes"), elsewhere.path().join("Notes")).unwrap();
            match replaced_by {
                "a link to it" => {
                    std::os::unix::fs::symlink(elsewhere.path().join("Notes"), root.join("Notes"))
                        .unwrap();
                }
                "a link loop" => std::os::unix::fs::symlink("Notes", root.join("Notes")).unwrap(),
                _ => std::fs::write(root.join("Notes"), "a file\n").unwrap(),
            }

            folder.scan().unwrap();

            assert_eq!(marks(&folder).len(), 1, "{replaced_by}");
            let path = format!("Notes/{private}");
            let kept = folder.kept_files().unwrap();
            let listed: Vec<&super::KeptFile> =
                kept.iter().filter(|file| file.path == path).collect();
            assert_eq!(listed.len(), 1, "{replaced_by}: {kept:?}");
            assert!(
                listed[0].reason.contains("no longer at its path")
                    && listed[0].reason.contains("--forget"),
                "{replaced_by}: {kept:?}"
            );
            let done = forgotten(&folder, &path);
            assert_eq!(
                done.forgotten,
                std::slice::from_ref(&path),
                "{replaced_by}: {done:?}"
            );
            assert!(marks(&folder).is_empty(), "{replaced_by}");
            assert!(
                elsewhere.path().join("Notes").join(&private).is_file(),
                "{replaced_by}: it deleted the file"
            );
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_discard_mark_stays_while_its_directory_cannot_be_read() {
        let (dir, root, private) = stopped_discard(false);
        let folder = Folder::open(&root, None).unwrap();
        let path = format!("Notes/{private}");
        {
            let _locked = crate::test_folders::locked(root.join("Notes"), 0o000);
            folder.scan().unwrap();
            assert_eq!(marks(&folder).len(), 1);
            let kept = folder.kept_files().unwrap();
            let listed: Vec<&super::KeptFile> =
                kept.iter().filter(|file| file.path == path).collect();
            assert_eq!(listed.len(), 1, "{kept:?}");
            assert!(
                listed[0].reason.contains("cannot read the directory"),
                "{kept:?}"
            );
            let done = forgotten(&folder, &path);
            assert!(done.forgotten.is_empty(), "{done:?}");
            assert!(
                done.not_forgotten[0]
                    .reason
                    .contains("cannot read the directory"),
                "{done:?}"
            );
            assert_eq!(marks(&folder).len(), 1);
        }
        assert!(root.join(&path).is_file());
        drop(dir);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_discard_mark_proves_its_directory_across_a_remount() {
        let (_dir, root, private) = stopped_discard(false);
        let folder = Folder::open(&root, None).unwrap();
        let (key, mark) = marks(&folder).pop().unwrap();
        let mut mark = mark.unwrap();
        let (device, inode) = mark.aside_at.unwrap();
        mark.aside_at = Some((device.wrapping_add(1), inode));
        state::set_discarding(&folder.core.conn().unwrap(), &mark).unwrap();
        assert_eq!(marks(&folder)[0].0, key);
        std::fs::remove_file(root.join("Notes").join(&private)).unwrap();

        folder.scan().unwrap();

        assert!(marks(&folder).is_empty());
    }

    // The witness is `a_discard_mark_whose_file_is_gone_from_its_own_directory_clears`.
    #[cfg(debug_assertions)]
    #[test]
    fn a_discard_mark_with_no_directory_identity_stays_listed_until_forgotten() {
        let (_dir, root, private) = stopped_discard(false);
        let folder = Folder::open(&root, None).unwrap();
        let mark = marks(&folder).pop().unwrap().1.unwrap();
        state::set_discarding(
            &folder.core.conn().unwrap(),
            &state::Discarding {
                aside_at: None,
                ..mark
            },
        )
        .unwrap();
        let path = format!("Notes/{private}");
        std::fs::remove_file(root.join(&path)).unwrap();

        folder.scan().unwrap();

        assert_eq!(marks(&folder).len(), 1);
        assert!(listed_saying(
            &folder,
            &path,
            "cannot tell whether this directory"
        ));
        assert_eq!(
            forgotten(&folder, &path).forgotten,
            std::slice::from_ref(&path)
        );
        assert!(marks(&folder).is_empty());
        assert!(
            folder
                .kept_files()
                .unwrap()
                .iter()
                .all(|file| file.path != path)
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    fn an_unreadable_discard_mark_is_listed_until_forgotten_once_its_file_is_gone() {
        let (_dir, root, private) = stopped_discard(false);
        let folder = Folder::open(&root, None).unwrap();
        let changed = folder
            .core
            .conn()
            .unwrap()
            .execute(
                "UPDATE meta SET value = 'unreadable' WHERE key LIKE 'folder_discarding:%'",
                [],
            )
            .unwrap();
        assert_eq!(changed, 1);
        let path = format!("Notes/{private}");
        {
            let _locked = crate::test_folders::locked(root.join("Notes"), 0o000);
            assert!(listed_saying(
                &folder,
                &path,
                "cannot read the directory this path is in"
            ));
            let done = forgotten(&folder, &path);
            assert!(done.forgotten.is_empty(), "{done:?}");
            assert!(
                done.not_forgotten[0]
                    .reason
                    .contains("cannot read the directory"),
                "{done:?}"
            );
        }
        assert!(listed_saying(
            &folder,
            &path,
            "Delete the file when it is not needed"
        ));
        let done = forgotten(&folder, &path);
        assert!(done.forgotten.is_empty(), "{done:?}");
        assert!(
            done.not_forgotten[0]
                .reason
                .contains("a file is at this path"),
            "{done:?}"
        );
        assert!(root.join(&path).is_file());

        std::fs::remove_file(root.join(&path)).unwrap();
        folder.scan().unwrap();
        folder.scan().unwrap();
        folder.discard_kept().unwrap();

        assert!(listed_saying(&folder, &path, "no file is at this path now"));
        assert!(listed_saying(&folder, &path, "--forget"));
        assert_eq!(
            forgotten(&folder, &path).forgotten,
            std::slice::from_ref(&path)
        );
        assert!(marks(&folder).is_empty());
        assert!(
            folder
                .kept_files()
                .unwrap()
                .iter()
                .all(|file| file.path != path)
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    fn forgetting_refuses_a_kept_file_and_a_path_with_no_record() {
        let (_dir, folder, root, path) = kept_aside(false);

        let done = folder
            .forget_kept(&[path.clone(), "Notes/missing.md".into(), path.clone()])
            .unwrap();

        assert!(done.forgotten.is_empty(), "{done:?}");
        let refused: Vec<(&str, &str)> = done
            .not_forgotten
            .iter()
            .map(|file| (file.path.as_str(), file.reason.as_str()))
            .collect();
        assert_eq!(refused.len(), 2, "{done:?}");
        assert_eq!(refused[0].0, path);
        assert!(refused[0].1.contains("--discard"), "{done:?}");
        assert_eq!(refused[1].0, "Notes/missing.md");
        assert!(root.join(&path).is_file());
        assert_eq!(listed(&root, &folder.kept_files().unwrap()), [(path, true)]);
    }

    #[test]
    fn a_text_the_person_chose_to_keep_stays_listed_until_its_directory_leaves_the_folder() {
        for include in [&[] as &[&str], &["/Work/"]] {
            let settings = serde_json::json!({ "query": {}, "include": include });
            let (dir, folder) = super::super::test_support::scanned_folder_with(settings, None);
            let root = dir.path();
            std::fs::create_dir(root.join("Work")).unwrap();
            let place = folder.place_dir("Work").unwrap();
            let at = landing::identity(&place.metadata().unwrap());
            let mut retained = landing::keep_text(&place, "Note.md", b"mine\n").unwrap();
            retained.since -= landing::RETAINED_FOR + 60;
            let name = retained.kept.clone();
            super::super::state::set_retained(
                &folder.core.conn().unwrap(),
                &super::super::state::Retained {
                    dir: "Work".into(),
                    dir_at: at,
                    aside: "Work".into(),
                    aside_at: at,
                    retained,
                    base: None,
                },
            )
            .unwrap();
            let listed = || -> Vec<String> {
                let kept = folder.kept_files().unwrap();
                kept.into_iter().map(|file| file.path).collect()
            };

            std::fs::rename(root.join("Work"), root.join("Archive")).unwrap();
            folder.scan().unwrap();
            assert_eq!(listed(), [format!("Archive/{name}")]);
            assert_eq!(
                std::fs::read(root.join("Archive").join(&name)).unwrap(),
                b"mine\n"
            );

            let away = tempfile::tempdir().unwrap();
            std::fs::rename(root.join("Archive"), away.path().join("Archive")).unwrap();
            let report = folder.scan().unwrap();
            assert_eq!(listed(), Vec::<String>::new());
            let said = &report.flagged[0].reason;
            assert!(said.contains("no longer in the folder"), "{said}");
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn kept_files_past_the_open_file_limit_are_each_looked_at() {
        let (dir, folder) = scanned_folder();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("Notes")).unwrap();
        let at = landing::identity(&std::fs::metadata(root.join("Notes")).unwrap());
        let conn = folder.core.conn().unwrap();
        for n in 0..200 {
            let id = format!("{n:032}");
            let kept = landing::reserved(&id);
            std::fs::write(root.join("Notes").join(&kept), "as set aside\n").unwrap();
            let metadata = std::fs::metadata(root.join("Notes").join(&kept)).unwrap();
            let (device, inode) = landing::identity(&metadata);
            super::super::state::set_retained(
                &conn,
                &super::super::state::Retained {
                    dir: "Notes".into(),
                    dir_at: at,
                    aside: "Notes".into(),
                    aside_at: at,
                    retained: landing::Retained {
                        id,
                        kind: landing::Displaced::Exchange,
                        target: format!("Plan {n}.md"),
                        kept: kept.to_string_lossy().into_owned(),
                        ours: None,
                        read: landing::Object {
                            device,
                            inode,
                            length: Some(metadata.len()),
                            modified: None,
                            hash: Some(super::super::state::hash(b"as set aside\n")),
                            born: None,
                        },
                        changed: None,
                        since: landing::seconds(crate::clock::system_time()),
                        writers: None,
                    },
                    base: None,
                },
            )
            .unwrap();
        }
        drop(conn);
        // Under launchd's default of 256, with room for what the test process already holds.
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: `limit` is plain data, written by `getrlimit` and read by `setrlimit`.
        unsafe {
            assert_eq!(libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit), 0);
            limit.rlim_cur = 128;
            assert_eq!(libc::setrlimit(libc::RLIMIT_NOFILE, &limit), 0);
        }

        folder.settle_retained().unwrap();

        assert_eq!(reserved_in(&root.join("Notes")).len(), 0);
    }
}
