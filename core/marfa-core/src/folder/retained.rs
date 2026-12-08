use super::bases::{Generation, PutBack};
use super::{
    Directory, Folder, Rows, carries_frontmatter, device, document, identity, in_state, joined,
    landing, line_of, state, writers,
};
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
    KeptFile {
        path: joined(&row.aside, &retained.kept),
        writers: match retained.writers {
            Some(writers::Writers::Open) => "open",
            Some(writers::Writers::Unknown) => "unknown",
            Some(writers::Writers::None) | None => "none",
        },
        until: (retained.writers == Some(writers::Writers::Unknown)).then(|| until(retained)),
        reason: retained_reason(&from, retained),
        from,
    }
}

pub(super) const UNREAD: &str = "Marfa could not read its record";

fn unread_file(row: &state::Unread) -> KeptFile {
    KeptFile {
        path: joined(&row.aside, &row.kept),
        from: row.from.clone(),
        writers: "unknown",
        until: None,
        reason: UNREAD.into(),
    }
}

fn left_reason(left: &str) -> String {
    format!(
        "{left}, so it stays under this name until Marfa can put it back; delete it when it is not needed"
    )
}

pub(super) fn retained_reason(path: &str, retained: &landing::Retained) -> String {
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

const SETTLED_AT_ONCE: usize = 128;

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
        bound.held = Some(super::judge::unproven_hold());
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
        PutBack::Unknown => bound.held = Some(super::judge::unproven_hold()),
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
        let mut moved: std::collections::HashMap<String, Vec<(String, state::Discarding)>> =
            std::collections::HashMap::new();
        let mut files = Vec::new();
        for (path, mark) in state::discarding(&conn)? {
            match mark {
                Some(mark) => {
                    let gone = self
                        .place_dir(&mark.aside)
                        .and_then(|aside| aside.entry_identity(Path::new(&mark.private)))
                        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound);
                    if !gone {
                        moved.entry(mark.id.clone()).or_default().push((path, mark));
                    }
                }
                None => files.push(KeptFile {
                    path,
                    from: String::new(),
                    writers: "unknown",
                    until: None,
                    reason: format!("{UNREAD}; delete it when it is not needed"),
                }),
            }
        }
        for row in state::retained(&conn)? {
            let (id, mut file) = match &row {
                Ok(row) => (&row.retained.id, kept_file(row)),
                Err(row) => (&row.id, unread_file(row)),
            };
            let first = moved
                .get_mut(id)
                .and_then(|marks| (!marks.is_empty()).then(|| marks.remove(0)));
            if let Some((path, mark)) = first {
                file.path = path;
                if let Some(left) = &mark.left {
                    file.reason = left_reason(left);
                }
            }
            files.push(file);
        }
        files.extend(moved.into_values().flatten().map(|(path, mark)| {
            KeptFile {
                path,
                reason: left_reason(
                    mark.left
                        .as_deref()
                        .unwrap_or("Marfa stopped as it discarded it"),
                ),
                from: mark.from,
                writers: "unknown",
                until: None,
            }
        }));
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
                for row in batch {
                    match row {
                        Ok(row) => {
                            if let Some(open) = self.retained_open(&conn, row, now)? {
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
            let Some(mark) = mark else { continue };
            let Ok(aside) = self.place_dir(&mark.aside) else {
                continue;
            };
            let private = Path::new(&mark.private);
            match aside.entry_identity(private) {
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    state::clear_discarding_at(conn, &path)?;
                    continue;
                }
                Err(_) => continue,
            }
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
    ) -> Result<Option<(Directory, Directory, std::fs::File)>> {
        let retained = &row.retained;
        let places = self
            .displaced_dir(&row.dir, row.dir_at)
            .and_then(|dir| Ok((dir, self.displaced_dir(&row.aside, row.aside_at)?)));
        let (dir, aside) = match places {
            Ok(places) => places,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if now >= retained.since.saturating_add(landing::RETAINED_FOR) {
                    let tx = conn.unchecked_transaction()?;
                    state::put_kept(
                        &tx,
                        &joined(&row.aside, &retained.kept),
                        &format!(
                            "Marfa set {} aside while a program might still write to it, and its directory is no longer in the folder; the file stays under this name wherever the directory now is",
                            joined(&row.dir, &retained.target)
                        ),
                    )?;
                    state::clear_retained(&tx, &retained.id)?;
                    tx.commit()?;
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
    fn probe_case2_a_mark_is_cleared_against_a_directory_that_replaced_the_aside() {
        let (_dir, root, private) = stopped_discard(false);
        let folder = Folder::open(&root, None).unwrap();
        // The witness: before the move, the private file is listed.
        let before = listed(&root, &folder.kept_files().unwrap());
        assert!(
            before.contains(&(format!("Notes/{private}"), true)),
            "{before:?}"
        );
        std::fs::rename(root.join("Notes"), root.join("Elsewhere")).unwrap();
        std::fs::create_dir(root.join("Notes")).unwrap();
        let listed_now = listed(&root, &folder.kept_files().unwrap());
        eprintln!("PROBE2 listed after the move, before any scan: {listed_now:?}");
        folder.scan().unwrap();
        let marks = state::discarding(&folder.core.conn().unwrap()).unwrap();
        let kept = listed(&root, &folder.kept_files().unwrap());
        eprintln!("PROBE2 marks after scan: {marks:?}; listed: {kept:?}");
        assert!(root.join("Elsewhere").join(&private).is_file());
        assert!(
            !marks.is_empty(),
            "the mark was cleared while its private file is still in Elsewhere/"
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    fn probe_case3_an_unreadable_mark_whose_file_is_gone_is_listed_for_ever() {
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
        // The witness: while the file is there, it is listed.
        let before = listed(&root, &folder.kept_files().unwrap());
        eprintln!("PROBE3 listed with the file present: {before:?}");
        assert!(before.contains(&(format!("Notes/{private}"), true)));
        std::fs::remove_file(root.join("Notes").join(&private)).unwrap();
        folder.scan().unwrap();
        folder.scan().unwrap();
        let discarded = folder.discard_kept().unwrap();
        eprintln!("PROBE3 discard_kept: {discarded:?}");
        let kept = folder.kept_files().unwrap();
        eprintln!("PROBE3 listed after scans and discard: {kept:?}");
        assert!(
            kept.iter()
                .all(|file| file.path != format!("Notes/{private}")),
            "an unreadable mark whose file is gone is still listed: {kept:?}"
        );
    }
}
