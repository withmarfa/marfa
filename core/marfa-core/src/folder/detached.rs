use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use super::{Captured, Flagged, Folder, Result, device, state};
use crate::directory::{Directory, FileType};

/// The flag of a directory whose files are held because their places cannot be read.
pub const AWAY: &str = "away";

pub(super) fn beneath(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir)
        .is_some_and(|rest| rest.starts_with('/'))
}

// By device number, which another volume can take once this one is gone, so kept no longer than a scan.
#[derive(Default)]
pub(super) struct Volumes(RefCell<HashMap<u64, String>>);

impl Volumes {
    pub(super) fn ids(&self) -> HashSet<String> {
        self.0.borrow().values().cloned().collect()
    }

    fn id(&self, device: u64, directory: &Directory) -> String {
        self.0
            .borrow_mut()
            .entry(device)
            .or_insert_with(|| volume_id(directory).unwrap_or_else(|_| format!("device {device}")))
            .clone()
    }
}

#[cfg(all(test, unix))]
fn volume_id(directory: &Directory) -> std::io::Result<String> {
    match super::foreign_volume(directory) {
        Some((_, name)) => Ok(name),
        None => directory.volume(),
    }
}

#[cfg(not(all(test, unix)))]
fn volume_id(directory: &Directory) -> std::io::Result<String> {
    directory.volume()
}

// The volume a directory of the folder is on, followed down from the folder's own directory.
#[derive(Clone)]
pub(super) struct On {
    own: Option<u64>,
    device: Option<u64>,
    pub(super) volume: state::Volume,
}

impl On {
    pub(super) fn root(root: &Directory) -> On {
        let own = device(root);
        On {
            own,
            device: own,
            volume: state::Volume::Own,
        }
    }

    pub(super) fn enter(&self, child: &Directory, at: &str, volumes: &Volumes) -> On {
        let on = device(child);
        let volume = if on == self.device {
            self.volume.clone()
        } else {
            on.filter(|_| on != self.own)
                .map_or(state::Volume::Own, |device| state::Volume::Mounted {
                    id: volumes.id(device, child),
                    at: at.to_string(),
                })
        };
        On {
            own: self.own,
            device: on,
            volume,
        }
    }
}

// What stands now where a file's directory was: the first directory on its path that cannot be entered, and the volume of the nearest one that can.
#[derive(Clone)]
struct Place {
    barred: Option<(FileType, String)>,
    volume: state::Volume,
}

pub(super) struct Places<'a> {
    folder: &'a Folder,
    volumes: &'a Volumes,
    seen: RefCell<HashMap<String, Place>>,
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

impl Places<'_> {
    fn of(&self, path: &str) -> Place {
        let dir = parent(path);
        if let Some(place) = self.seen.borrow().get(dir) {
            return place.clone();
        }
        let place = self.look(dir);
        self.seen
            .borrow_mut()
            .insert(dir.to_string(), place.clone());
        place
    }

    fn look(&self, dir: &str) -> Place {
        let mut directory = self.folder.root_dir.clone();
        let mut on = On::root(&directory);
        let mut barred = None;
        for (end, name) in dir
            .split('/')
            .scan(0, |end, name| {
                let at = *end + name.len();
                *end = at + 1;
                Some((at, name))
            })
            .filter(|(_, name)| !name.is_empty())
        {
            let at = &dir[..end];
            let name = Path::new(name);
            let Ok(child) = directory.child(name, false) else {
                barred = directory
                    .entry_kind(name)
                    .ok()
                    .filter(|kind| matches!(kind, FileType::Symlink | FileType::Directory))
                    .map(|kind| (kind, at.to_string()));
                break;
            };
            on = on.enter(&child, at, self.volumes);
            directory = child;
        }
        Place {
            barred,
            volume: on.volume,
        }
    }

    pub(super) fn volume(&self, path: &str) -> state::Volume {
        self.of(path).volume
    }

    // Why a missing file cannot be told from one the person deleted: the place it was last read at cannot be read now, or not on the volume it was read on.
    pub(super) fn away(&self, path: &str, read: &state::Volume) -> Option<state::Unsure> {
        use state::Volume::{Mounted, Own, Unrecorded};
        let Place { barred, volume } = self.of(path);
        let held = |directory: &str, link: bool, reason: String| {
            Some(state::Unsure {
                away: Some(Box::new(state::Away {
                    directory: directory.into(),
                    link,
                    kept: false,
                    read: read.clone(),
                })),
                ..state::Unsure::why(reason)
            })
        };
        match barred {
            Some((FileType::Symlink, at)) => {
                let reason =
                    format!("{at} became a symbolic link, which the folder does not follow");
                return held(&at, true, reason);
            }
            Some((_, at)) => return held(&at, false, format!("{at} cannot be read")),
            None => {}
        }
        let itself = self.folder.root_dir.entry_kind(Path::new(path));
        if matches!(itself, Ok(FileType::Symlink)) {
            let reason =
                "symbolic links took the files' places, and the folder does not follow links";
            return held(parent(path), true, reason.into());
        }
        match (&volume, read) {
            (_, Unrecorded) | (Own | Unrecorded, Own) => None,
            _ if volume == *read => None,
            (Mounted { id, at }, Mounted { id: was, at: read })
                if id == was || beneath(read, at) =>
            {
                held(read, false, unmounted(read))
            }
            (Mounted { at, .. }, _) => {
                held(at, false, format!("another volume is mounted at {at}"))
            }
            (_, Mounted { at, .. }) => held(at, false, unmounted(at)),
        }
    }

    // What still holds a file that was held for its place. A volume that is back holds nothing. A link's hold outlives the link, because the directory can be on its way back.
    pub(super) fn holding(&self, path: &str, was: &state::Away) -> Option<state::Unsure> {
        let now = self.away(path, &was.read);
        if now.is_none() && !was.link {
            return None;
        }
        let mut held = now.unwrap_or_else(|| state::Unsure {
            away: Some(Box::new(was.clone())),
            ..state::Unsure::why(
                "a symbolic link was on the path, and no scan has found every file back since",
            )
        });
        if let Some(away) = &mut held.away {
            away.link |= was.link;
            away.kept = was.kept;
        }
        Some(held)
    }

    // What holds a missing file, by its record and its place as it is now. A file that a scan found gone where it could read the place waits for a volume, and is not held.
    pub(super) fn held(
        &self,
        path: &str,
        read: &state::Volume,
        row: Option<&state::Journaled>,
    ) -> Option<state::Unsure> {
        let Some(row) = row else {
            return self.away(path, read);
        };
        match &row.kept {
            Some(state::Kept::Unsure(held)) => match &held.away {
                Some(away) => self.holding(path, away),
                None => Some(held.clone()),
            },
            Some(state::Kept::Arriving) => None,
            None => self.away(path, read).filter(state::Unsure::linked),
        }
    }
}

fn unmounted(at: &str) -> String {
    format!("the volume last read at {at} is not mounted there")
}

impl Folder {
    pub(super) fn places<'a>(&'a self, volumes: &'a Volumes) -> Places<'a> {
        Places {
            folder: self,
            volumes,
            seen: RefCell::default(),
        }
    }

    pub(super) fn away_now(&self, path: &str, read: &state::Volume) -> Option<state::Unsure> {
        self.places(&Volumes::default()).away(path, read)
    }

    // Why a file written at the path now would lie beneath a volume later: its file was read on one, and none is mounted there.
    pub(super) fn covered_later(&self, path: &str, read: &state::Volume) -> Option<String> {
        let state::Volume::Mounted { at, .. } = read else {
            return None;
        };
        let now = self.volume_now(path);
        let mounted = matches!(&now, state::Volume::Mounted { at: now, .. } if now == at);
        (beneath(path, at) && !mounted).then(|| unmounted(at))
    }

    pub(super) fn volume_now(&self, path: &str) -> state::Volume {
        self.places(&Volumes::default()).volume(path)
    }

    pub(super) fn record_volumes<'a>(
        &self,
        captured: impl Fn(&str) -> Option<&'a Captured>,
        crossed: bool,
    ) -> Result<()> {
        let conn = self.core.conn()?;
        if !crossed && !state::any_volume(&conn)? {
            return Ok(());
        }
        let tx = conn.unchecked_transaction()?;
        for file in state::file_volumes(&tx)? {
            if let Some(captured) = captured(&file.path)
                && captured.volume != file.volume
            {
                state::set_volume(&tx, &file, &captured.volume)?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    // Looks again at the place of each file held for it. Returns one file of each directory that still cannot be read.
    pub(super) fn settle_away(&self) -> Result<Unread> {
        let volumes = Volumes::default();
        let places = self.places(&volumes);
        let conn = self.core.conn()?;
        let mut unread = Unread::new();
        let tx = conn.unchecked_transaction()?;
        for row in state::journaled(&tx)? {
            let Some(held) = row.away() else { continue };
            let Some(was) = &held.away else { continue };
            match places.holding(&row.path, was) {
                Some(now) => {
                    if places.away(&row.path, &was.read).is_some() {
                        note(&mut unread, &row.path, &now);
                    }
                    if &now != held {
                        let kept = state::Kept::Unsure(now);
                        state::journal_keep(&tx, &row.path, &row.item_id, Some(&kept))?;
                    }
                }
                // The scan journals it anew if its file is not back.
                None if state::item_in_folder(&tx, &row.item_id)? => {
                    state::journal_clear(&tx, &row.path, &row.item_id)?;
                }
                None => state::journal_restart(&tx, &row.path, &row.item_id)?,
            }
        }
        tx.commit()?;
        Ok(unread)
    }
}

// By directory, a file held because its place cannot be read, and the volume that file was last read on.
pub(super) type Unread = BTreeMap<String, (String, state::Volume)>;

pub(super) fn note(unread: &mut Unread, path: &str, held: &state::Unsure) {
    if let Some(away) = &held.away {
        unread
            .entry(away.directory.clone())
            .or_insert_with(|| (path.to_string(), away.read.clone()));
    }
}

pub(super) fn directories<'a>(
    held: impl IntoIterator<Item = &'a state::Unsure>,
) -> impl Iterator<Item = Flagged> {
    let found: BTreeSet<(&str, &str)> = held
        .into_iter()
        .filter_map(|held| Some((held.said()?.directory.as_str(), held.reason.as_str())))
        .collect();
    found.into_iter().map(|(directory, reason)| Flagged {
        path: directory.into(),
        flag: AWAY,
        reason: reason.into(),
        item: None,
        over_limit: false,
    })
}
