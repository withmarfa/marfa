use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use serde_json::Value;

use super::lists::Lists;
use super::placement::{cleaned, path_of};
use super::{Flagged, Folder, LINK_EDGE, bytes_of, fields, pull, state};
use crate::Result;
use crate::body::embed::{
    Candidate, Pick, answers, carries_frontmatter, dir_of, file_like, held, is_note, joined, named,
    read_as,
};
use crate::model::{Item, ItemState};
use marfa_rules::body::{self as text, Embed};
use marfa_rules::catalog::Catalog;
use marfa_rules::names::{folded, name_of, same};

pub const ATTACHMENT_EDGE: &str = "attached-to";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Target {
    At(String),
    /// `![[name]]` as a pull reads it: placed by name once the files are known.
    Named(String),
    Outside,
    /// A file's name that no file the folder sends answers to.
    Nothing,
    /// A path a raw space runs through, which names no file.
    Spaced,
}

/// The files a scan walked, indexed once so resolving an embed costs a lookup;
/// both keys folded, as macOS and Obsidian compare names.
pub(super) struct Files {
    by_path: HashMap<String, String>,
    by_name: HashMap<String, Vec<String>>,
}

impl Files {
    pub fn of(paths: &[String]) -> Files {
        let mut files = Files {
            by_path: HashMap::new(),
            by_name: HashMap::new(),
        };
        for path in paths {
            files.by_path.insert(folded(path), path.clone());
            files
                .by_name
                .entry(folded(name_of(path)))
                .or_default()
                .push(path.clone());
        }
        files
    }

    /// Whether a file already stands at `path` or at a name a folder reads as
    /// the same.
    pub fn holds_as(&self, path: &str) -> bool {
        self.by_path.contains_key(&folded(path))
    }

    pub fn insert(&mut self, path: &str) {
        self.by_path.insert(folded(path), path.to_string());
        self.by_name
            .entry(folded(name_of(path)))
            .or_default()
            .push(path.to_string());
    }

    pub fn remove(&mut self, path: &str) {
        self.by_path.remove(&folded(path));
        let name = folded(name_of(path));
        if let Some(found) = self.by_name.get_mut(&name) {
            found.retain(|held| held != path);
            if found.is_empty() {
                self.by_name.remove(&name);
            }
        }
    }

    fn at(&self, path: &str) -> Option<String> {
        self.by_path.get(&folded(path)).cloned()
    }

    fn named(&self, host: &str, name: &str) -> Option<String> {
        let found = self.by_name.get(&folded(name_of(name)))?;
        named(host, name, found.iter().map(String::as_str))
    }
}

/// Where an embed in the file at `host` points among the files the walk
/// found; `None` for an embed of a note, which is text in the body.
pub(super) fn on_disk(host: &str, embed: &Embed, files: &Files) -> Option<Target> {
    let Some((name, by_name)) = read_as(embed) else {
        let Embed::Spaced { path, .. } = embed else {
            return None;
        };
        return file_like(path).then_some(Target::Spaced);
    };
    if is_note(name) {
        return None;
    }
    let found = if by_name {
        files.named(host, name)
    } else {
        match joined(host, name) {
            None => return Some(Target::Outside),
            Some(at) => files.at(&at),
        }
    };
    match found {
        Some(at) if is_note(&at) => None,
        Some(at) => Some(Target::At(at)),
        None => file_like(name).then_some(Target::Nothing),
    }
}

pub(super) fn reason(raw: &str, target: &Target) -> String {
    match target {
        Target::Outside => format!(
            "{raw} leads out of the folder, so the folder neither sends nor writes a file at that path"
        ),
        Target::Spaced => format!(
            "{raw} has a raw space in its path, which ends a Markdown path, so it names no file and no attachment of this file is removed until it does; write the space as %20, or the path inside < >"
        ),
        Target::At(_) | Target::Named(_) | Target::Nothing => format!(
            "{raw} names no file the folder sends, so no attachment of this file is removed until it does"
        ),
    }
}

fn unattached(raw: &str) -> String {
    format!(
        "{raw} names no attachment of this file the folder can read, so no file is written for it"
    )
}

/// An embed in an item's body, and the attachment the copy reads it as.
pub(super) struct Shown {
    pub raw: String,
    pub item: Option<String>,
    pub target: Target,
}

/// Where each file a document here embeds or has attached is written, and
/// what was reported.
#[derive(Default)]
pub(super) struct Embedded {
    pub at: BTreeMap<String, String>,
    pub reports: Vec<Flagged>,
}

pub(super) fn reported(path: &str, reason: String) -> Flagged {
    Flagged {
        path: path.to_string(),
        flag: "embed",
        reason,
        item: None,
    }
}

impl Folder {
    fn placed_at(&self, id: &str) -> Result<Option<String>> {
        Ok(self
            .placement(id)?
            .and_then(|edge| path_of(&edge).and_then(cleaned)))
    }

    /// The paths an item already goes by here: its placement and its file.
    fn own_paths(&self, id: &str) -> Result<Vec<String>> {
        let mut paths: Vec<String> = self.placed_at(id)?.into_iter().collect();
        paths.extend(state::bound_to_item(&*self.core.conn()?, id)?.map(|bound| bound.path));
        Ok(paths)
    }

    /// The files an embed in the host's body can name: those attached to it,
    /// then those it references and has not attached, as an embed's own edge
    /// is a reference.
    fn embeddable(
        &self,
        host: &str,
        catalog: &Catalog,
    ) -> Result<(Vec<Candidate>, Vec<Candidate>)> {
        let attached: Vec<String> = self
            .core
            .edges_to(host)?
            .into_iter()
            .filter(|edge| edge.edge_type == ATTACHMENT_EDGE)
            .map(|edge| edge.from_id)
            .collect();
        let referenced: Vec<String> = self
            .core
            .edges_from(host)?
            .into_iter()
            .filter(|edge| edge.edge_type == LINK_EDGE && !attached.contains(&edge.to_id))
            .map(|edge| edge.to_id)
            .collect();
        Ok((
            self.candidates(attached, catalog)?,
            self.candidates(referenced, catalog)?,
        ))
    }

    /// Each of `ids` that is a file, once, with the names it goes by here.
    fn candidates(&self, ids: Vec<String>, catalog: &Catalog) -> Result<Vec<Candidate>> {
        let mut found: Vec<Candidate> = Vec::new();
        for id in ids {
            if found.iter().any(|held| held.id == id) {
                continue;
            }
            let Some(item) = self.core.get(&id)? else {
                continue;
            };
            if bytes_of(&item, catalog).is_none() {
                continue;
            }
            let paths: Vec<String> = state::bound_to_item(&*self.core.conn()?, &item.id)?
                .map(|bound| bound.path)
                .into_iter()
                .collect();
            let mut names: Vec<String> = paths.iter().map(|path| folded(name_of(path))).collect();
            if let Some(title) = item
                .properties
                .get(fields::title_field(catalog, &item.r#type))
                .and_then(Value::as_str)
            {
                names.push(folded(title.trim()));
            }
            found.push(Candidate {
                id: item.id,
                paths,
                names,
            });
        }
        Ok(found)
    }

    /// The embeds of files in an item's body, each read as the file its path
    /// or name gives among the item's attachments, and only where none
    /// answers among the files it references.
    pub(super) fn shown_in(
        &self,
        host: &Item,
        host_path: &str,
        body: &str,
        catalog: &Catalog,
    ) -> Result<Vec<Shown>> {
        if !carries_frontmatter(Path::new(host_path)) {
            return Ok(Vec::new());
        }
        let embeds = text::embeds(body);
        if embeds.is_empty() {
            return Ok(Vec::new());
        }
        let (attached, referenced) = self.embeddable(&host.id, catalog)?;
        let host_paths = [host_path.to_string()];
        let read = |name: &str, by_name: bool| match held(
            &attached,
            &referenced,
            &host_paths,
            name,
            by_name,
        ) {
            Pick::One(id) => Some(id),
            Pick::Many | Pick::None => None,
        };
        let mut shown = Vec::new();
        for embed in &embeds {
            let raw = embed.raw().to_string();
            let Some((name, named)) = read_as(embed) else {
                if let Embed::Spaced { path, .. } = embed
                    && file_like(path)
                {
                    shown.push(Shown {
                        raw,
                        item: None,
                        target: Target::Spaced,
                    });
                }
                continue;
            };
            if is_note(name) {
                continue;
            }
            let (item, target) = if named {
                (read(name, true), Target::Named(name.to_string()))
            } else {
                match joined(host_path, name) {
                    None => (None, Target::Outside),
                    Some(at) => (read(name, false), Target::At(at)),
                }
            };
            if item.is_some() || target == Target::Outside || file_like(name) {
                shown.push(Shown { raw, item, target });
            }
        }
        Ok(shown)
    }

    /// Where each file a document here embeds or has attached is written. An
    /// embedded file goes where its link says, the first in path order where
    /// its links name more than one path. A file attached to a document and
    /// embedded by none goes beside the document, unless the query holds it
    /// on its own and its own placement says where.
    pub(super) fn embedded(
        &self,
        hosts: &[(&Item, String)],
        members: &HashSet<String>,
        catalog: &Catalog,
        lists: &Lists,
    ) -> Result<Embedded> {
        struct Link {
            path: String,
            host: String,
            raw: String,
        }
        let mut embedded = Embedded::default();
        let mut links: BTreeMap<String, Vec<Link>> = BTreeMap::new();
        let mut by_name: Vec<(String, String, String, String)> = Vec::new();
        for (host, host_path) in hosts {
            let body = host
                .properties
                .get(fields::body_field(catalog, &host.r#type))
                .and_then(Value::as_str)
                .unwrap_or_default();
            for shown in self.shown_in(host, host_path, body, catalog)? {
                match (shown.item, shown.target) {
                    (Some(id), Target::At(path)) => {
                        // A link differing from the file only in case or form
                        // names it, and the file keeps its own name.
                        let path = self
                            .own_paths(&id)?
                            .into_iter()
                            .find(|own| same(own, &path))
                            .unwrap_or(path);
                        links.entry(id).or_default().push(Link {
                            path,
                            host: host_path.clone(),
                            raw: shown.raw,
                        });
                    }
                    (Some(id), Target::Named(name)) => {
                        by_name.push((host_path.clone(), shown.raw, id, name));
                    }
                    (None, Target::At(_) | Target::Named(_)) => {
                        embedded
                            .reports
                            .push(reported(host_path, unattached(&shown.raw)));
                    }
                    (_, target) => {
                        embedded
                            .reports
                            .push(reported(host_path, reason(&shown.raw, &target)));
                    }
                }
            }
        }
        // In one order on every machine; a placement the name answers to is
        // where the file already sits, and otherwise a file of that name here.
        by_name.sort();
        for (host, raw, id, name) in by_name {
            let placed = self.placed_at(&id)?.filter(|path| answers(path, &name));
            let path = match placed {
                Some(path) => path,
                None => {
                    let bound =
                        state::bound_to_item(&*self.core.conn()?, &id)?.map(|bound| bound.path);
                    let linked: Vec<String> = links
                        .get(&id)
                        .map(|found| found.iter().map(|link| link.path.clone()).collect())
                        .unwrap_or_default();
                    named(
                        &host,
                        &name,
                        bound.iter().chain(&linked).map(String::as_str),
                    )
                    .unwrap_or_else(|| {
                        if name.contains('/') {
                            name.trim_start_matches('/').to_string()
                        } else {
                            format!("{}{name}", dir_of(&host))
                        }
                    })
                }
            };
            links.entry(id).or_default().push(Link { path, host, raw });
        }
        self.beside_documents(hosts, &links, members, catalog, &mut embedded)?;
        for (id, mut found) in links {
            found.sort_by(|a, b| a.path.cmp(&b.path));
            let first = found[0].path.clone();
            for link in &found {
                if !same(&link.path, &first) {
                    embedded.reports.push(reported(
                        &link.host,
                        format!(
                            "{} names {}, and another link names the same file at {first}, first in path order, where it is written",
                            link.raw, link.path
                        ),
                    ));
                }
            }
            match cleaned(&first).filter(|path| self.writes_at(lists, path)) {
                Some(path) => {
                    embedded.at.insert(id, path);
                }
                None => embedded.reports.push(reported(
                    &found[0].host,
                    format!("{} names a path the folder does not write", found[0].raw),
                )),
            }
        }
        Ok(embedded)
    }

    /// Places each file attached to a document here that no embed shows and
    /// the query does not hold on its own: where it already sits beside one
    /// of its documents, else beside the first of them in path order, under
    /// the name it has here or the one its title makes. Every other document
    /// it is attached to in another directory is reported.
    fn beside_documents<T>(
        &self,
        hosts: &[(&Item, String)],
        links: &BTreeMap<String, T>,
        members: &HashSet<String>,
        catalog: &Catalog,
        embedded: &mut Embedded,
    ) -> Result<()> {
        let host_paths: HashMap<&str, &str> = hosts
            .iter()
            .map(|(host, path)| (host.id.as_str(), path.as_str()))
            .collect();
        let mut attached: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        for edge in self.core.edges_of_type(ATTACHMENT_EDGE)? {
            let Some(host) = host_paths.get(edge.to_id.as_str()) else {
                continue;
            };
            if links.contains_key(&edge.from_id) || members.contains(&edge.from_id) {
                continue;
            }
            attached.entry(edge.from_id).or_default().push(host);
        }
        for (id, mut found) in attached {
            let Some(item) = self.core.get(&id)? else {
                continue;
            };
            if bytes_of(&item, catalog).is_none()
                || !matches!(item.state, ItemState::Active | ItemState::Archived)
            {
                continue;
            }
            found.sort_unstable();
            found.dedup();
            let own = self.own_paths(&id)?;
            let beside = |path: &str| found.iter().any(|host| same(dir_of(host), dir_of(path)));
            let path = match own.iter().find(|path| beside(path)) {
                Some(path) => path.clone(),
                None => {
                    let name = own.first().map_or_else(
                        || pull::new_name(&item, catalog),
                        |path| name_of(path).to_string(),
                    );
                    format!("{}{name}", dir_of(found[0]))
                }
            };
            for host in found
                .iter()
                .filter(|host| !same(dir_of(host), dir_of(&path)))
            {
                embedded.reports.push(Flagged {
                    path: (*host).to_string(),
                    flag: "attachment",
                    reason: format!(
                        "{} is attached to this file and to another in another directory, and is written once, at {path}",
                        name_of(&path)
                    ),
                    item: None,
                });
            }
            if let Some(path) = cleaned(&path) {
                embedded.at.insert(id, path);
            }
        }
        Ok(())
    }
}
