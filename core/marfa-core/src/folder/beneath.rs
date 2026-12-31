use std::borrow::Cow;
use std::io::{Read, Seek};
use std::path::Path;

use marfa_rules::names;
use serde_json::{Map, Value};

use super::settings::Settings;
use super::{Folder, STATE_DIR, identity, state};
use crate::directory::{Directory, FileType, Metadata, Mode, OFlags};
use crate::error::CoreError;
use crate::http::ByIdRead;
use crate::{Result, catch_up, store};

/// What a pass did about a folder narrowed beneath a file of its own.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct BeneathReport {
    /// The path the folder's query named.
    pub path: String,
    /// The item the folder now narrows beneath, once the pass has written
    /// its id in the path's place.
    pub resolved: Option<String>,
    /// Why the path still names no item.
    pub waiting: Option<String>,
}

pub(super) enum PendingBeneath {
    No,
    Unbound(Option<String>),
    Bound(Box<Settings>),
}

struct Named {
    on_disk: String,
    bound: Option<state::Bound>,
    unread: Option<String>,
}

const ATTEMPTS: usize = 3;

const META_BENEATH_WAITING: &str = "folder_beneath_waiting";

impl Folder {
    pub fn beneath_waiting(&self) -> Option<String> {
        self.settings()
            .ok()
            .and_then(|settings| settings.pending_beneath().map(str::to_string))
    }

    pub fn beneath_waiting_reason(&self) -> Result<Option<String>> {
        let Some(path) = self.beneath_waiting() else {
            return Ok(None);
        };
        let Some(kept) = store::meta_get(&*self.core.conn()?, META_BENEATH_WAITING)? else {
            return Ok(None);
        };
        let Ok((said, why)) = serde_json::from_str::<(String, String)>(&kept) else {
            return Ok(None);
        };
        Ok(names::same(&said, &path).then_some(why))
    }

    fn file_beneath(&self, path: &str) -> Result<Option<Named>> {
        let Some(on_disk) = self.file_named(path) else {
            return Ok(None);
        };
        let file = match self
            .root_dir
            .open_file(Path::new(&on_disk), OFlags::RDONLY, Mode::empty())
        {
            Ok(file) => file,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidInput
                ) =>
            {
                return Ok(None);
            }
            Err(error) => {
                return Ok(Some(Named {
                    on_disk,
                    bound: None,
                    unread: Some(error.to_string()),
                }));
            }
        };
        let bound = {
            let conn = self.core.conn()?;
            match state::bound_at(&conn, &on_disk)? {
                Some(bound) => Some(bound),
                None => match state::bound_paths(&conn)?
                    .into_iter()
                    .find(|(held, _)| names::same(held, &on_disk))
                {
                    Some((held, _)) => state::bound_at(&conn, &held)?,
                    None => None,
                },
            }
        };
        let (bound, unread) =
            match bound.map(|bound| holds(&bound, &file).map(|held| (bound, held))) {
                None => (None, None),
                Some(Ok((bound, true))) => (Some(bound), None),
                Some(Ok((_, false))) => (None, None),
                Some(Err(error)) => (None, Some(error.to_string())),
            };
        Ok(Some(Named {
            on_disk,
            bound,
            unread,
        }))
    }

    pub(super) fn pending_beneath_of(&self, settings: &Settings) -> Result<PendingBeneath> {
        let Some(path) = settings.pending_beneath() else {
            return Ok(PendingBeneath::No);
        };
        Ok(match self.file_beneath(path)? {
            Some(Named {
                bound: Some(bound), ..
            }) => PendingBeneath::Bound(Box::new(settings.beneath_item(&bound.item_id))),
            named => PendingBeneath::Unbound(named.map(|named| named.on_disk)),
        })
    }

    pub(super) fn holds_by<'a>(&self, settings: &'a Settings) -> Result<Cow<'a, Settings>> {
        let Some(path) = settings.pending_beneath() else {
            return Ok(Cow::Borrowed(settings));
        };
        let bound = self.file_beneath(path)?.and_then(|named| named.bound);
        Ok(match bound {
            Some(bound) => Cow::Owned(settings.beneath_item(&bound.item_id)),
            None => Cow::Borrowed(settings),
        })
    }

    pub(super) fn file_named(&self, path: &str) -> Option<String> {
        let parts: Vec<&str> = path.split('/').collect();
        if names::same(parts.first()?, STATE_DIR) {
            return None;
        }
        named_in(&self.root_dir, &parts, "")
    }

    fn unsendable(&self, settings: &Settings, named: Option<&Named>) -> Result<Option<String>> {
        let Some(named) = named else {
            return Ok(Some(format!(
                "there is no such file in {}",
                self.root.display()
            )));
        };
        let path = named.on_disk.as_str();
        if !settings.lists()?.takes(path) {
            return Ok(Some(
                "the folder's include and ignore lists do not take it".into(),
            ));
        }
        let catalog = crate::catalog::load(&*self.core.conn()?)?;
        if !self.pushes(Path::new(path), settings, &catalog) {
            return Ok(Some(
                "the folder's query holds no type of item that file becomes".into(),
            ));
        }
        Ok(None)
    }

    pub(super) fn beneath_refusal(&self, settings: &Settings) -> Result<Option<String>> {
        let Some(path) = settings.pending_beneath() else {
            return Ok(None);
        };
        let named = self.file_beneath(path)?;
        if named.as_ref().is_some_and(|named| named.bound.is_some()) {
            return Ok(None);
        }
        Ok(self.unsendable(settings, named.as_ref())?.map(|why| {
            format!(
                "the folder narrows beneath the file {path}, and {why}; put the file there, or change `query.beneath` with `marfa folders update`"
            )
        }))
    }

    pub(super) fn check_beneath_file(&self) -> Result<()> {
        match self.beneath_refusal(&self.settings()?)? {
            Some(refusal) => Err(CoreError::Invalid(refusal)),
            None => Ok(()),
        }
    }

    pub(super) fn resolve_beneath(&self) -> Result<Option<BeneathReport>> {
        let report = self.name_file_beneath()?;
        let waiting = report
            .as_ref()
            .and_then(|said| Some((&said.path, said.waiting.as_ref()?)))
            .map(|waiting| serde_json::to_string(&waiting))
            .transpose()?;
        let conn = self.core.conn()?;
        if store::meta_get(&conn, META_BENEATH_WAITING)? != waiting {
            match &waiting {
                Some(kept) => store::meta_set(&conn, META_BENEATH_WAITING, kept)?,
                None => store::meta_delete(&conn, META_BENEATH_WAITING)?,
            }
        }
        Ok(report)
    }

    fn name_file_beneath(&self) -> Result<Option<BeneathReport>> {
        let Ok(settings) = self.settings() else {
            return Ok(None);
        };
        let Some(path) = settings.pending_beneath().map(str::to_string) else {
            return Ok(None);
        };
        let waiting = |why: String| {
            Ok(Some(BeneathReport {
                path: path.clone(),
                resolved: None,
                waiting: Some(why),
            }))
        };
        let named = self.file_beneath(&path)?;
        let Some(bound) = named.as_ref().and_then(|named| named.bound.clone()) else {
            let why = match (self.unsendable(&settings, named.as_ref())?, named) {
                (Some(why), _) => why,
                (
                    None,
                    Some(Named {
                        unread: Some(error),
                        ..
                    }),
                ) => {
                    format!("Marfa cannot read it: {error}")
                }
                (None, _) => "the folder has not sent it yet".into(),
            };
            return waiting(format!("the file has no item: {why}"));
        };
        let item = {
            let http = self.core.http()?;
            catch_up::read_confirming(&self.core, http, |http| http.item_answered(&bound.item_id))
        };
        let why = match item {
            Ok(ByIdRead::Row(row)) if matches!(row.item.state.as_str(), "active" | "archived") => {
                return self.name_beneath(&path, &bound.item_id);
            }
            Ok(ByIdRead::Row(_)) => "its item is in the bin".to_string(),
            Ok(ByIdRead::Absent(_)) => match (&bound.held, bound.writes.refused.first()) {
                (Some(held), _) => format!("the folder holds the file back: {held}"),
                (None, Some(refused)) => format!("the server refused it: {}", refused.reason),
                (None, None) => "the server holds no item for it yet".to_string(),
            },
            Err(error) if error.is_environmental() => format!("not sent yet: {error}"),
            Err(error) => return Err(error),
        };
        waiting(format!("the file has no item: {why}"))
    }

    fn name_beneath(&self, path: &str, item: &str) -> Result<Option<BeneathReport>> {
        let report = |resolved: Option<String>, waiting: Option<String>| {
            Ok(Some(BeneathReport {
                path: path.to_string(),
                resolved,
                waiting,
            }))
        };
        for _ in 0..ATTEMPTS {
            let row = self.row_on_server()?;
            let now = Settings::of_wire(&row.item)?;
            match now.pending_beneath() {
                None => {
                    let named = now.query.beneath.clone();
                    self.core.hold_answered(&self.folder, self.core.http()?);
                    return report(named, None);
                }
                Some(other) if !names::same(other, path) => {
                    return report(
                        None,
                        Some(format!("the query now narrows beneath {other}, not {path}")),
                    );
                }
                Some(_) => {}
            }
            let mut query = match row.item.properties.get("query") {
                Some(Value::Object(query)) => query.clone(),
                _ => Map::new(),
            };
            query.insert("beneath".into(), Value::String(item.to_string()));
            let mut changes = Map::new();
            changes.insert("query".into(), Value::Object(query));
            let key = format!("{}-beneath-{item}-{}", self.folder, row.item.version);
            self.core.cleared_to_send(&crate::NEVER_STOPPED)?;
            match self
                .core
                .change_folder(&self.folder, &changes, row.item.version, Some(&key))
            {
                Ok(_) => return report(Some(item.to_string()), None),
                Err(CoreError::Server {
                    status: 409, code, ..
                }) if code == "version_conflict" => {}
                Err(error) if error.is_environmental() => {
                    return report(None, Some(format!("not sent yet: {error}")));
                }
                Err(error @ CoreError::Forbidden { .. }) => {
                    return report(
                        None,
                        Some(format!(
                            "this key cannot change the folder, which takes write access to `system.folder`: {error}"
                        )),
                    );
                }
                Err(
                    error @ (CoreError::Validation { .. }
                    | CoreError::NotFound { .. }
                    | CoreError::Server { .. }),
                ) => {
                    return report(None, Some(format!("the folder door refused it: {error}")));
                }
                Err(error) => return Err(error),
            }
        }
        report(
            None,
            Some("the folder's query kept changing under it".into()),
        )
    }
}

fn holds(bound: &state::Bound, mut file: &std::fs::File) -> std::io::Result<bool> {
    if let Some(id) = super::elsewhere::id_of_reader(file)? {
        return Ok(id == bound.item_id);
    }
    if bound.identity.is_some()
        && identity::of(&Metadata::of(file)?).map(|found| found.key()) == bound.identity
    {
        return Ok(true);
    }
    file.rewind()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(state::hash(&bytes) == bound.content_hash)
}

fn named_in(directory: &Directory, parts: &[&str], above: &str) -> Option<String> {
    let (part, rest) = parts.split_first()?;
    let wanted = if rest.is_empty() {
        FileType::RegularFile
    } else {
        FileType::Directory
    };
    let mut same: Vec<String> = directory
        .entries()
        .ok()?
        .into_iter()
        .filter_map(|name| name.into_string().ok())
        .filter(|name| names::same(name, part))
        .filter(|name| directory.entry_kind(Path::new(name)).ok() == Some(wanted))
        .collect();
    same.sort();
    same.into_iter().find_map(|name| {
        let at = if above.is_empty() {
            name.clone()
        } else {
            format!("{above}/{name}")
        };
        if rest.is_empty() {
            return Some(at);
        }
        let child = directory.child(Path::new(&name), false).ok()?;
        named_in(&child, rest, &at)
    })
}

#[cfg(test)]
mod tests {
    use super::super::test_support::scanned_folder;

    #[test]
    fn a_binding_at_the_path_beneath_holds_only_the_file_it_bound() {
        let (dir, folder) = scanned_folder();
        let root = dir.path();
        std::fs::create_dir(root.join("Projects")).unwrap();
        std::fs::write(root.join("Projects/Plan.md"), "the plan\n").unwrap();
        assert_eq!(folder.scan().unwrap().created, 1);
        let bound = |folder: &super::Folder| {
            folder
                .file_beneath("projects/plan.md")
                .unwrap()
                .and_then(|named| named.bound)
                .map(|bound| bound.item_id)
        };
        // The witness: the binding holds the file the scan read, edited in place since.
        let item = bound(&folder).expect("the scanned file is bound");
        let edited = std::fs::read_to_string(root.join("Projects/Plan.md")).unwrap() + "more\n";
        std::fs::write(root.join("Projects/Plan.md"), &edited).unwrap();
        assert_eq!(bound(&folder).as_deref(), Some(item.as_str()));

        std::fs::remove_file(root.join("Projects/Plan.md")).unwrap();
        std::fs::write(root.join("Projects/Plan.md"), "another plan\n").unwrap();
        assert_eq!(bound(&folder), None);
        let named = folder.file_beneath("projects/plan.md").unwrap().unwrap();
        assert_eq!(named.on_disk, "Projects/Plan.md");

        std::fs::remove_file(root.join("Projects/Plan.md")).unwrap();
        std::fs::write(
            root.join("Projects/Plan.md"),
            "---\nmarfa_id: 01a00000-0000-7000-8000-0000000000ff\n---\nanother item's plan\n",
        )
        .unwrap();
        assert_eq!(bound(&folder), None);

        std::fs::remove_file(root.join("Projects/Plan.md")).unwrap();
        assert!(folder.file_beneath("projects/plan.md").unwrap().is_none());
    }
}
