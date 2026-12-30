use std::io::Read;

use super::bases::Generation;
use super::{
    CoreError, Directory, Flagged, Folder, HashMap, HashSet, Mode, OFlags, Path, Result, STATE_DIR,
    WalkRoute, device, identity, is_loop, landing, retained, state, swap_root, writers,
};

pub(super) struct Guarded<'a> {
    pub(super) directory: Directory,
    pub(super) name: std::ffi::OsString,
    aside: Directory,
    rows: Rows<'a>,
    writers: &'a writers::Census,
}

impl Guarded<'_> {
    pub(super) fn guard(&self) -> landing::Guard<'_> {
        landing::Guard {
            aside: &self.aside,
            ledger: &self.rows,
            beside: !in_state(&self.rows.dir),
            writers: self.writers,
        }
    }
}

pub(super) fn in_state(dir: &str) -> bool {
    Path::new(dir).starts_with(STATE_DIR)
}

pub(super) struct Rows<'a> {
    pub(super) conn: &'a rusqlite::Connection,
    pub(super) dir: String,
    pub(super) dir_at: (u64, u64),
    pub(super) aside: String,
    pub(super) aside_at: (u64, u64),
    pub(super) follow: Option<Follow<'a>>,
}

pub(super) struct Follow<'a> {
    pub(super) from: String,
    pub(super) dir: &'a Directory,
    pub(super) name: &'a Path,
}

impl Rows<'_> {
    fn clear_following(
        &self,
        displacement: &landing::Displacement,
        follow: &Follow<'_>,
    ) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        if let Some(bound) = state::bound_at(&tx, &follow.from)? {
            follow_binding(&tx, bound, follow)?;
        }
        state::clear_displaced(&tx, &displacement.id)?;
        tx.commit()?;
        Ok(())
    }
}

fn follow_binding(
    conn: &rusqlite::Connection,
    bound: state::Bound,
    follow: &Follow<'_>,
) -> Result<()> {
    let io = |error: std::io::Error| CoreError::Io(error.to_string());
    let file = match follow
        .dir
        .open_file(follow.name, OFlags::RDONLY, Mode::empty())
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(io(error)),
    };
    let metadata = file.metadata().map_err(io)?;
    let item_id = bound.item_id.clone();
    let settled = match bound.writes.landing.clone() {
        None => Some(bound),
        Some(landing) => {
            let mut bytes = Vec::new();
            (&file).read_to_end(&mut bytes).map_err(io)?;
            if state::hash(&bytes) == bound.content_hash {
                let mut landed = bound;
                landed.writes.landing = None;
                Some(landed)
            } else {
                landing.before.map(|before| *before)
            }
        }
    };
    match settled {
        Some(settled) => state::bind(
            conn,
            &state::Bound {
                path: follow.from.clone(),
                identity: identity::unshared(&metadata).map(|found| found.key()),
                ..settled
            },
        ),
        None => {
            state::unbind(conn, &follow.from)?;
            state::journal_clear(conn, &follow.from, &item_id)
        }
    }
}

impl Rows<'_> {
    fn refuse_outside(&self) -> std::io::Result<()> {
        if state::in_folder(&self.dir) && state::in_folder(&self.aside) {
            return Ok(());
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Marfa keeps no record of a place outside the folder",
        ))
    }

    /// folder-files/write-retained-base-apart: read from the record as it stood before a pull bound its own write over it.
    fn base_of(&self, displacement: &landing::Displacement) -> Result<Option<Generation>> {
        let Some(read) = displacement.read.hash.as_deref() else {
            return Ok(None);
        };
        let Some(bound) = state::bound_at(self.conn, &joined(&self.dir, &displacement.target))?
        else {
            return Ok(None);
        };
        let bases = match bound.writes.landing {
            Some(landing) => match landing.before {
                Some(before) => before.bases,
                None => return Ok(None),
            },
            None => bound.bases,
        };
        Ok(bases.read_as(read).cloned())
    }
}

impl landing::Ledger for Rows<'_> {
    fn record(&self, displacement: &landing::Displacement) -> std::io::Result<()> {
        self.refuse_outside()?;
        let io = |error: CoreError| std::io::Error::other(error.to_string());
        state::set_displaced(
            self.conn,
            &state::Displaced {
                dir: self.dir.clone(),
                dir_at: self.dir_at,
                aside: self.aside.clone(),
                aside_at: self.aside_at,
                displacement: displacement.clone(),
                base: self.base_of(displacement).map_err(io)?,
            },
        )
        .map_err(io)
    }

    fn clear(&self, displacement: &landing::Displacement) {
        let _ = match &self.follow {
            Some(follow) => self.clear_following(displacement, follow),
            None => state::clear_displaced(self.conn, &displacement.id),
        };
    }

    fn retain(&self, retained: &landing::Retained) -> std::io::Result<()> {
        self.refuse_outside()?;
        let io = |error: CoreError| std::io::Error::other(error.to_string());
        state::set_retained(
            self.conn,
            &state::Retained {
                dir: self.dir.clone(),
                dir_at: self.dir_at,
                aside: self.aside.clone(),
                aside_at: self.aside_at,
                retained: retained.clone(),
                base: state::displaced_base(self.conn, &retained.id).map_err(io)?,
            },
        )
        .map_err(io)
    }

    fn discarding(
        &self,
        retained: &landing::Retained,
        private: &Path,
        mark: landing::Mark<'_>,
    ) -> std::io::Result<()> {
        self.refuse_outside()?;
        let discarding = state::Discarding {
            id: retained.id.clone(),
            aside: self.aside.clone(),
            kept: retained.kept.clone(),
            private: private.to_string_lossy().into_owned(),
            from: joined(&self.dir, &retained.target),
            left: None,
            aside_at: Some(self.aside_at),
        };
        state::mark_discarding(self.conn, discarding, mark)
            .map_err(|error| std::io::Error::other(error.to_string()))
    }

    fn kept(&self, name: &Path, aside: bool, reason: String) {
        let _ = state::put_kept(
            self.conn,
            &joined(
                if aside { &self.aside } else { &self.dir },
                &name.to_string_lossy(),
            ),
            &reason,
        );
    }
}

pub(super) fn named_as(path: &str, name: &str) -> bool {
    Path::new(path).file_name() == Some(std::ffi::OsStr::new(name))
}

// folder-files/write-crash-outside-reported
pub(super) fn outside_reason(path: &str, from: &str) -> String {
    let set_aside = if from.is_empty() {
        format!("Marfa set a file aside as {path}")
    } else {
        format!("Marfa set {from} aside as {path}")
    };
    format!(
        "{set_aside}, and its record names a place outside the folder. Marfa does not open, change or delete files outside the folder, so it leaves this file and its record as they are; check the file, and move or delete it yourself"
    )
}

pub(super) fn joined(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

fn settle_row(
    conn: &rusqlite::Connection,
    row: &state::Displaced,
    (dir, dir_place): (&Directory, &str),
    (aside, aside_place): (&Directory, &str),
    root_device: Option<u64>,
    writers: &writers::Census,
) -> Result<()> {
    let target = Path::new(&row.displacement.target);
    let rows = Rows {
        conn,
        dir: dir_place.to_string(),
        dir_at: row.dir_at,
        aside: aside_place.to_string(),
        aside_at: row.aside_at,
        follow: (dir_place != row.dir).then(|| Follow {
            from: joined(&row.dir, &row.displacement.target),
            dir,
            name: target,
        }),
    };
    let guard = landing::Guard {
        aside,
        ledger: &rows,
        beside: !in_state(dir_place),
        writers,
    };
    let displacement = remounted(row, dir, root_device);
    if let Err(error) = landing::settle(dir, guard, &displacement) {
        state::put_kept(
            conn,
            &joined(aside_place, &row.displacement.kept),
            &format!("Marfa moved it aside and could not put it back: {error}"),
        )?;
    }
    Ok(())
}

pub(super) fn same_directory(
    found: (u64, u64),
    recorded: (u64, u64),
    root_device: Option<u64>,
) -> bool {
    found.1 == recorded.1 && (found.0 == recorded.0 || root_device != Some(recorded.0))
}

fn remounted(
    row: &state::Displaced,
    dir: &Directory,
    root_device: Option<u64>,
) -> landing::Displacement {
    let mut displacement = row.displacement.clone();
    let recorded = row.dir_at.0;
    if root_device == Some(recorded) {
        return displacement;
    }
    let Ok(now) = dir.metadata().map(|found| landing::identity(&found).0) else {
        return displacement;
    };
    for object in std::iter::once(&mut displacement.read)
        .chain(displacement.ours.as_mut().map(|(_, ours)| ours))
    {
        if object.device == recorded {
            object.device = now;
        }
    }
    displacement
}

impl Folder {
    pub(super) fn land(
        &self,
        conn: &rusqlite::Connection,
        path: &Path,
        fill: impl FnOnce(&mut std::fs::File, &Path) -> std::io::Result<()>,
        still: impl FnOnce(Option<&[u8]>) -> bool,
    ) -> std::result::Result<std::fs::Metadata, landing::Unlanded> {
        if let Some(gone) = self.root_gone() {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, gone).into());
        }
        let place = self.guarded(conn, path, true)?;
        swap_root(&self.root, "replace-root-before-publication");
        landing::land_at(
            &place.directory,
            place.guard(),
            Path::new(&place.name),
            fill,
            still,
        )
    }

    pub(super) fn land_ordered(
        &self,
        conn: &rusqlite::Connection,
        path: &Path,
        fill: impl FnOnce(&mut std::fs::File, &Path) -> std::io::Result<()>,
        still: impl FnOnce(Option<&[u8]>) -> bool,
    ) -> std::result::Result<std::fs::Metadata, landing::Unlanded> {
        if let Some(gone) = self.root_gone() {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, gone).into());
        }
        let place = self.guarded(conn, path, true)?;
        swap_root(&self.root, "replace-root-before-publication");
        let name = Path::new(&place.name);
        if self.on_one_volume(&place.directory) {
            landing::land_ordered_at(
                &place.directory,
                place.guard(),
                &self.unflushed,
                name,
                fill,
                still,
            )
        } else {
            landing::land_at(&place.directory, place.guard(), name, fill, still)
        }
    }

    pub(super) fn guarded<'a>(
        &'a self,
        conn: &'a rusqlite::Connection,
        path: &Path,
        create: bool,
    ) -> std::io::Result<Guarded<'a>> {
        let relative = path
            .strip_prefix(&self.root)
            .map_err(|_| std::io::Error::other("path outside folder"))?;
        let (directory, name) = self.location(path, create)?;
        let dir = relative
            .parent()
            .map(|parent| parent.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (aside, aside_place) = if relative.starts_with(STATE_DIR) {
            (self.root_dir.clone(), String::new())
        } else {
            (directory.clone(), dir.clone())
        };
        Ok(Guarded {
            rows: Rows {
                conn,
                dir,
                dir_at: landing::identity(&directory.metadata()?),
                aside: aside_place,
                aside_at: landing::identity(&aside.metadata()?),
                follow: None,
            },
            directory,
            name,
            aside,
            writers: &self.writers,
        })
    }

    pub(super) fn displaced_dir(&self, place: &str, at: (u64, u64)) -> std::io::Result<Directory> {
        let directory = self.place_dir(place)?;
        if !same_directory(
            landing::identity(&directory.metadata()?),
            at,
            device(&self.root_dir),
        ) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "another directory has its name",
            ));
        }
        Ok(directory)
    }

    pub(super) fn place_dir(&self, place: &str) -> std::io::Result<Directory> {
        if !state::in_folder(place) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Marfa does not open a place outside the folder",
            ));
        }
        let place = Path::new(place);
        Ok(if place.as_os_str().is_empty() {
            self.root_dir.clone()
        } else if let Ok(below) = place.strip_prefix(STATE_DIR) {
            if below.as_os_str().is_empty() {
                self.state_dir.clone()
            } else {
                self.state_dir.child(below, false)?
            }
        } else {
            self.root_dir.child(place, false)?
        })
    }

    fn displaced_dirs(&self, row: &state::Displaced) -> std::io::Result<(Directory, Directory)> {
        let dir = self.displaced_dir(&row.dir, row.dir_at)?;
        Ok((dir, self.displaced_dir(&row.aside, row.aside_at)?))
    }

    fn displaced_away(&self, row: &state::Displaced) -> bool {
        self.displaced_dirs(row)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    }

    fn kept_stands(&self, aside: &str, kept: &str) -> bool {
        self.place_dir(aside)
            .is_ok_and(|dir| dir.entry_kind(Path::new(kept)).is_ok())
    }

    pub(super) fn aside_astray(&self) -> Result<bool> {
        let conn = self.core.conn()?;
        Ok(state::displaced(&conn)?
            .into_iter()
            .flatten()
            .any(|row| !row.outside() && self.displaced_dirs(&row).is_err())
            || state::retained(&conn)?.into_iter().any(|row| match row {
                Ok(row) => !row.outside() && !self.kept_stands(&row.aside, &row.retained.kept),
                Err(row) => !row.outside && !self.kept_stands(&row.aside, &row.kept),
            }))
    }

    pub(super) fn displaced_paths(&self) -> Result<HashSet<String>> {
        Ok(state::displaced(&*self.core.conn()?)?
            .into_iter()
            .flatten()
            .filter(|row| !row.outside() && self.displaced_away(row))
            .map(|row| joined(&row.dir, &row.displacement.target))
            .collect())
    }

    pub(super) fn settle_landings(&self) -> Result<()> {
        let waiting = self.displaced_paths()?;
        state::settle_landings(&*self.core.conn()?, &self.root_dir, &waiting)
    }

    pub(super) fn settle_displaced(&self) -> Result<()> {
        let conn = self.core.conn()?;
        let root_device = device(&self.root_dir);
        for row in state::displaced(&conn)? {
            let row = match row {
                Ok(row) if row.outside() => {
                    let path = joined(&row.aside, &row.displacement.kept);
                    let from = joined(&row.dir, &row.displacement.target);
                    state::put_kept(&conn, &path, &outside_reason(&path, &from))?;
                    continue;
                }
                Ok(row) => row,
                Err(row) if row.outside => {
                    let path = joined(&row.aside, &row.kept);
                    state::put_kept(&conn, &path, &outside_reason(&path, &row.from))?;
                    continue;
                }
                Err(row) => {
                    state::clear_displaced(&conn, &row.id)?;
                    continue;
                }
            };
            match self.displaced_dirs(&row) {
                Ok((dir, aside)) => settle_row(
                    &conn,
                    &row,
                    (&dir, &row.dir),
                    (&aside, &row.aside),
                    root_device,
                    &self.writers,
                )?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => state::put_kept(
                    &conn,
                    &joined(&row.aside, &row.displacement.kept),
                    &format!("Marfa moved it aside and cannot reach it to put it back: {error}"),
                )?,
            }
        }
        Ok(())
    }

    pub(super) fn settle_found(&self, kept: &[(WalkRoute, String)]) -> Result<bool> {
        let conn = self.core.conn()?;
        let root_device = device(&self.root_dir);
        let mut settled = false;
        for row in state::displaced(&conn)?.into_iter().flatten() {
            if row.outside()
                || row.dir != row.aside
                || self.displaced_dir(&row.aside, row.aside_at).is_ok()
            {
                continue;
            }
            let found = kept
                .iter()
                .filter(|(_, path)| named_as(path, &row.displacement.kept))
                .find_map(|(route, path)| {
                    let dir = route.open().ok()?;
                    let at = landing::identity(&dir.metadata().ok()?);
                    same_directory(at, row.aside_at, root_device).then_some((dir, path))
                });
            let Some((dir, path)) = found else {
                continue;
            };
            let place = Path::new(path)
                .parent()
                .map(|parent| parent.to_string_lossy().into_owned())
                .unwrap_or_default();
            settle_row(
                &conn,
                &row,
                (&dir, &place),
                (&dir, &place),
                root_device,
                &self.writers,
            )?;
            settled = true;
        }
        Ok(settled)
    }

    pub(super) fn unsettled(
        &self,
        walked: &[(WalkRoute, String)],
    ) -> Result<Vec<(String, Flagged)>> {
        let conn = self.core.conn()?;
        Ok(state::displaced(&conn)?
            .into_iter()
            .flatten()
            .filter(|row| {
                self.displaced_away(row)
                    && !walked
                        .iter()
                        .any(|(_, path)| named_as(path, &row.displacement.kept))
            })
            .map(|row| {
                (
                    row.displacement.id.clone(),
                    Flagged {
                        path: joined(&row.aside, &row.displacement.kept),
                        flag: "kept",
                        reason: format!(
                            "Marfa moved {} here while it wrote or removed it, and this directory is no longer in the folder, so Marfa cannot put it back; the file stays under this name wherever the directory now is",
                            joined(&row.dir, &row.displacement.target)
                        ),
                        item: None,
                        over_limit: false,
                    },
                )
            })
            .collect())
    }

    pub(super) fn clear_unfound(&self, walked: &[(WalkRoute, String)]) -> Result<()> {
        let unfound = self.unsettled(walked)?;
        if unfound.is_empty() {
            return Ok(());
        }
        let conn = self.core.conn()?;
        let tx = conn.unchecked_transaction()?;
        for (id, flagged) in &unfound {
            state::put_kept(&tx, &flagged.path, &flagged.reason)?;
            state::clear_displaced(&tx, id)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(super) fn kept_report(&self, walked: &[(WalkRoute, String)]) -> Result<Vec<Flagged>> {
        self.follow_kept_texts(walked)?;
        let mut report = self.take_kept()?;
        for flagged in self.walked_kept(walked) {
            if !report.iter().any(|kept| kept.path == flagged.path) {
                report.push(flagged);
            }
        }
        Ok(report)
    }

    // A text the person chose to keep is where its directory was moved to.
    fn follow_kept_texts(&self, walked: &[(WalkRoute, String)]) -> Result<()> {
        let conn = self.core.conn()?;
        let rows = state::retained(&conn)?.into_iter().flatten();
        for mut row in rows.filter(|row| row.retained.chosen()) {
            let kept = &row.retained.kept;
            // A copy of its directory holds the name too.
            if self.kept_stands(&row.aside, kept) {
                continue;
            }
            let Some((_, path)) = walked.iter().find(|(_, path)| named_as(path, kept)) else {
                continue;
            };
            let dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
            if let Ok(place) = self.place_dir(dir).and_then(|place| place.metadata()) {
                let at = landing::identity(&place);
                (row.dir, row.dir_at) = (dir.into(), at);
                (row.aside, row.aside_at) = (dir.into(), at);
                state::set_retained(&conn, &row)?;
            }
        }
        Ok(())
    }

    pub(super) fn walked_kept<'a>(
        &self,
        walked: &'a [(WalkRoute, String)],
    ) -> impl Iterator<Item = Flagged> + 'a {
        let mut retained = self.retained_reasons();
        walked.iter().filter_map(move |(_, path)| {
            let reason = match retained.remove(path) {
                Some(reason) => reason?,
                None => "Marfa moved this file out of its path and could not tell whether it holds a change; check it, and delete it when it is not needed".into(),
            };
            Some(Flagged {
                path: path.clone(),
                flag: "kept",
                reason,
                item: None,
                over_limit: false,
            })
        })
    }

    // None for a text the person chose to keep, which only `folders kept` lists.
    fn retained_reasons(&self) -> HashMap<String, Option<String>> {
        let Ok(rows) = self.core.conn().and_then(|conn| state::retained(&conn)) else {
            return HashMap::new();
        };
        rows.into_iter()
            .map(|row| match row {
                Ok(row) => {
                    let retained = &row.retained;
                    let path = joined(&row.aside, &retained.kept);
                    let from = joined(&row.dir, &retained.target);
                    let reason = if row.outside() {
                        outside_reason(&path, &from)
                    } else {
                        retained::retained_reason(&from, retained)
                    };
                    (path, (!retained.chosen()).then_some(reason))
                }
                Err(row) => {
                    let path = joined(&row.aside, &row.kept);
                    let reason = if row.outside {
                        outside_reason(&path, &row.from)
                    } else {
                        retained::UNREAD.into()
                    };
                    (path, Some(reason))
                }
            })
            .collect()
    }

    pub(super) fn take_kept(&self) -> Result<Vec<Flagged>> {
        Ok(state::take_kept(&*self.core.conn()?)?
            .into_iter()
            .map(|(path, reason)| Flagged {
                path,
                flag: "kept",
                reason,
                item: None,
                over_limit: false,
            })
            .collect())
    }

    fn on_one_volume(&self, directory: &Directory) -> bool {
        match (
            device(directory),
            device(&self.root_dir),
            device(&self.state_dir),
        ) {
            (Some(there), Some(root), Some(store)) => there == root && root == store,
            _ => false,
        }
    }

    pub(super) fn flush_landed(&self) -> std::io::Result<()> {
        self.unflushed.flush(&self.root_dir)
    }

    pub(super) fn location(
        &self,
        path: &Path,
        create: bool,
    ) -> std::io::Result<(Directory, std::ffi::OsString)> {
        let relative = path
            .strip_prefix(&self.root)
            .map_err(|_| std::io::Error::other("path outside folder"))?;
        if let Ok(below) = relative.strip_prefix(STATE_DIR) {
            self.state_dir.parent(below, create)
        } else {
            self.root_dir.parent(relative, create)
        }
    }

    pub(super) fn read(&self, path: impl AsRef<Path>) -> std::io::Result<Vec<u8>> {
        let (directory, name) = self.location(path.as_ref(), false)?;
        directory.read(Path::new(&name))
    }

    pub(super) fn read_text(&self, path: impl AsRef<Path>) -> std::io::Result<String> {
        String::from_utf8(self.read(path)?)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
    }

    pub(super) fn metadata(&self, path: impl AsRef<Path>) -> std::io::Result<std::fs::Metadata> {
        let (directory, name) = self.location(path.as_ref(), false)?;
        directory.entry_metadata(Path::new(&name))
    }

    pub(super) fn exists(&self, path: impl AsRef<Path>) -> bool {
        self.location(path.as_ref(), false)
            .is_ok_and(|(directory, name)| directory.entry_kind(Path::new(&name)).is_ok())
    }

    pub(super) fn is_file(&self, path: impl AsRef<Path>) -> bool {
        self.file_at(path.as_ref()).unwrap_or(false)
    }

    pub(super) fn file_at(&self, path: &Path) -> std::io::Result<bool> {
        let kind = self
            .location(path, false)
            .and_then(|(directory, name)| directory.entry_kind(Path::new(&name)));
        match kind {
            Ok(kind) => Ok(kind == crate::directory::FileType::RegularFile),
            // Linux reports a parent that is a symbolic link as a loop.
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) || is_loop(&error) =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    pub(super) fn remove_file(
        &self,
        conn: &rusqlite::Connection,
        path: &Path,
        still: impl FnOnce(&[u8]) -> bool,
    ) -> std::io::Result<bool> {
        let place = self.guarded(conn, path, false)?;
        landing::remove_at(
            &place.directory,
            place.guard(),
            Path::new(&place.name),
            still,
        )
    }

    pub(super) fn inside(&self, dir: Option<&Path>) -> std::io::Result<()> {
        if let Some(gone) = self.root_gone() {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, gone));
        }
        if let Some(below) = dir.and_then(|dir| dir.strip_prefix(&self.root).ok()) {
            self.root_dir.child(below, true)?;
        }
        Ok(())
    }
}
