use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;

use super::{Captured, Flagged, Folder, Result, device, state};
use crate::directory::{Directory, FileType};

/// The flag of a directory that is a link, or whose volume is away, where that holds files.
pub const AWAY: &str = "away";

pub(super) fn beneath(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir)
        .is_some_and(|rest| rest.starts_with('/'))
}

// By device number, which another volume can take once this one is gone, so kept no longer than a scan.
#[derive(Default)]
pub(super) struct Volumes(RefCell<HashMap<u64, String>>);

impl Volumes {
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
    pub(super) volume: Option<Arc<state::Volume>>,
}

impl On {
    pub(super) fn root(root: &Directory) -> On {
        let own = device(root);
        On {
            own,
            device: own,
            volume: None,
        }
    }

    pub(super) fn enter(&self, child: &Directory, at: &str, volumes: &Volumes) -> On {
        let on = device(child);
        let volume = if on == self.device {
            self.volume.clone()
        } else {
            on.filter(|_| on != self.own).map(|device| {
                Arc::new(state::Volume {
                    id: volumes.id(device, child),
                    at: at.to_string(),
                })
            })
        };
        On {
            own: self.own,
            device: on,
            volume,
        }
    }
}

// What stands now where a file was: the first link on its path, or the volume of the nearest directory that exists.
#[derive(Clone)]
struct Place {
    link: Option<String>,
    volume: Option<Arc<state::Volume>>,
}

pub(super) struct Places<'a> {
    folder: &'a Folder,
    volumes: &'a Volumes,
    unread: bool,
    seen: RefCell<HashMap<String, Place>>,
}

impl Places<'_> {
    fn of(&self, path: &str) -> Place {
        let dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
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
        let mut link = None;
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
                if matches!(directory.entry_kind(name), Ok(FileType::Symlink)) {
                    link = Some(at.to_string());
                }
                break;
            };
            on = on.enter(&child, at, self.volumes);
            directory = child;
        }
        Place {
            link,
            volume: on.volume,
        }
    }

    pub(super) fn volume(&self, path: &str) -> Option<state::Volume> {
        self.of(path).volume.as_deref().cloned()
    }

    // Why a missing file cannot be told from one the person deleted: the place it was last read at cannot be read now, or not on the volume it was read on.
    pub(super) fn away(&self, path: &str, read: Option<&state::Volume>) -> Option<state::Unsure> {
        let Place { link, volume } = self.of(path);
        let held = |dir: &str, reason: String| state::Unsure {
            away: Some(dir.to_string()),
            ..state::Unsure::why(reason)
        };
        if let Some(dir) = link {
            return Some(held(
                &dir,
                format!("{dir} became a symbolic link, which the folder does not follow"),
            ));
        }
        if self.unread || volume.as_ref().map(|now| &now.id) == read.map(|read| &read.id) {
            return None;
        }
        Some(match (volume.as_deref(), read) {
            (Some(now), read) if read.is_none_or(|read| read.at == now.at) => {
                held(&now.at, format!("another volume was mounted at {}", now.at))
            }
            (_, read) => {
                let dir = &read?.at;
                held(dir, format!("the volume at {dir} was not connected"))
            }
        })
    }
}

impl Folder {
    pub(super) fn places<'a>(&'a self, volumes: &'a Volumes) -> Result<Places<'a>> {
        Ok(Places {
            folder: self,
            volumes,
            unread: state::volumes_unread(&*self.core.conn()?)?,
            seen: RefCell::default(),
        })
    }

    pub(super) fn away_now(
        &self,
        path: &str,
        read: Option<&state::Volume>,
    ) -> Result<Option<state::Unsure>> {
        Ok(self.places(&Volumes::default())?.away(path, read))
    }

    pub(super) fn volume_now(&self, path: &str) -> Result<Option<state::Volume>> {
        Ok(self.places(&Volumes::default())?.volume(path))
    }

    // `whole`: every file of the folder was looked for. In a store from before volumes were recorded, a file missing then counts as last read where its path leads, so it is deleted or not as if it had been.
    pub(super) fn record_volumes<'a>(
        &self,
        places: &Places<'_>,
        captured: impl Fn(&str) -> Option<&'a Captured>,
        crossed: bool,
        whole: bool,
    ) -> Result<()> {
        let first = places.unread && whole;
        let conn = self.core.conn()?;
        if !crossed && !first && !state::any_volume(&conn)? {
            return Ok(());
        }
        let tx = conn.unchecked_transaction()?;
        for file in state::file_volumes(&tx)? {
            let now = match captured(&file.path) {
                Some(captured) => captured.volume.as_deref().cloned(),
                None if first => places.volume(&file.path),
                None => continue,
            };
            if now != file.volume {
                state::set_volume(&tx, &file, now.as_ref())?;
            }
        }
        if first {
            state::set_volumes_read(&tx)?;
        }
        tx.commit()?;
        Ok(())
    }

    // The items whose files the person stopped syncing here while they are away, by the path the folder places each at. A record ends once its file could be read again.
    pub(super) fn passed_over(&self) -> Result<HashMap<String, String>> {
        let volumes = Volumes::default();
        let places = self.places(&volumes)?;
        let conn = self.core.conn()?;
        let mut passed = HashMap::new();
        for (item_id, file) in state::passed(&conn)? {
            if !state::item_in_folder(&conn, &item_id)?
                && places.away(&file.at, file.volume.as_ref()).is_some()
            {
                passed.insert(item_id, file.path);
            } else {
                state::clear_passed(&conn, &item_id)?;
            }
        }
        Ok(passed)
    }
}

pub(super) fn directories<'a>(
    held: impl IntoIterator<Item = &'a state::Unsure>,
) -> impl Iterator<Item = Flagged> {
    let mut found: BTreeMap<&str, &str> = BTreeMap::new();
    for unsure in held {
        if let Some(dir) = &unsure.away {
            found.entry(dir).or_insert(&unsure.reason);
        }
    }
    found.into_iter().map(|(dir, reason)| Flagged {
        path: dir.into(),
        flag: AWAY,
        reason: reason.into(),
        item: None,
        over_limit: false,
    })
}
