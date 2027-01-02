use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use serde_json::Value;

use super::lists::Lists;
use super::placement::{Withheld, cleaned, is_beside, path_of};
use super::state::{Awaited, Bound};
use super::{Flagged, Folder, LINK_EDGE, Scanned, bytes_of, fields, pull, state};
use crate::Result;
use crate::body::embed::{answers, named};
use crate::model::{Item, ItemState};
use marfa_rules::body::{self as text, Embed};
use marfa_rules::catalog::Catalog;
use marfa_rules::names::{folded, name_of, same};
use marfa_rules::resolve::{
    Candidate, FILE_TYPE, Pick, carries_frontmatter, dir_of, file_like, held, is_note, joined,
    read_as,
};

pub const ATTACHMENT_EDGE: &str = "attached-to";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Target {
    At(String),
    Named(String),
    Outside,
    Nothing,
    // A name whose extension is no known file type's: a file's once one answers to it, and maybe a note's until then.
    Unknown,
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

    pub fn answering(&self, host: &str, embed: &Awaited) -> Option<String> {
        if embed.by_name {
            self.named(host, &embed.name)
        } else {
            self.at(&joined(host, &embed.name)?)
        }
    }
}

pub(super) struct OnDisk {
    pub raw: String,
    pub target: Target,
    // None where the embed can come to name no file of the folder.
    pub named: Option<Awaited>,
}

pub(super) fn on_disk(host: &str, embed: &Embed, files: &Files) -> Option<OnDisk> {
    let raw = embed.raw().to_string();
    let Some((name, by_name)) = read_as(embed) else {
        let Embed::Spaced { path, .. } = embed else {
            return None;
        };
        return file_like(path).then_some(OnDisk {
            raw,
            target: Target::Spaced,
            named: None,
        });
    };
    if is_note(name) {
        return None;
    }
    if !by_name && joined(host, name).is_none() {
        return Some(OnDisk {
            raw,
            target: Target::Outside,
            named: None,
        });
    }
    let named = Awaited {
        name: name.to_string(),
        by_name,
    };
    let target = match files.answering(host, &named) {
        Some(at) if is_note(&at) => return None,
        Some(at) => Target::At(at),
        None if file_like(name) => Target::Nothing,
        None if Path::new(name).extension().is_some() => Target::Unknown,
        None => return None,
    };
    Some(OnDisk {
        raw,
        target,
        named: Some(named),
    })
}

// Names each embed as `on_disk` does: a later scan compares the two.
pub(super) fn every_awaited(host: &str, body: &str) -> Vec<Awaited> {
    let embeds = match carries_frontmatter(Path::new(host)) {
        true => text::embeds(body),
        false => Vec::new(),
    };
    embeds
        .iter()
        .filter_map(read_as)
        .filter(|(name, by_name)| !is_note(name) && (*by_name || joined(host, name).is_some()))
        .map(|(name, by_name)| Awaited {
            name: name.to_string(),
            by_name,
        })
        // folder-documents/edge-scan-stopped: no embed has this name, so the next scan makes every edge of the document.
        .chain([Awaited {
            name: String::new(),
            by_name: true,
        }])
        .collect()
}

pub(super) fn reason(raw: &str, target: &Target) -> String {
    match target {
        Target::Outside => format!(
            "{raw} leads out of the folder, so the folder neither sends nor writes a file at that path"
        ),
        Target::Spaced => format!(
            "{raw} has a raw space in its path, which ends a Markdown path, so it names no file and no attachment of this file is removed until it does; write the space as %20, or the path inside < >"
        ),
        Target::At(_) | Target::Named(_) | Target::Nothing | Target::Unknown => format!(
            "{raw} names no file the folder sends, so no attachment of this file is removed until it does"
        ),
    }
}

fn place_named(host: &str, name: &str, by_name: bool) -> Option<String> {
    match by_name {
        false => joined(host, name),
        true if name.contains('/') => Some(name.trim_start_matches('/').to_string()),
        true => Some(format!("{}{name}", dir_of(host))),
    }
}

fn recorded_names(document: &Bound, path: &str, by_path_only: bool) -> Option<bool> {
    let recorded = document.presentation.as_ref()?;
    Some(text::embeds(recorded.body()).iter().any(|embed| {
        read_as(embed)
            .filter(|(_, by_name)| !(by_path_only && *by_name))
            .and_then(|(name, by_name)| place_named(&document.path, name, by_name))
            .is_some_and(|named| same(&named, path))
    }))
}

// folder-documents/embed-placed-stays
fn moves(placed: &str, file: Option<&Bound>, document: Option<&Bound>, named: &str) -> bool {
    !same(placed, named)
        && !is_beside(placed, named)
        && file.is_some_and(|file| same(&file.path, placed))
        && document.is_some_and(|document| {
            recorded_names(document, named, false) == Some(false)
                || recorded_names(document, placed, true) == Some(true)
        })
}

fn unattached(raw: &str) -> String {
    format!(
        "{raw} names no attachment of this file the folder can read, so no file is written for it"
    )
}

pub(super) struct Shown {
    pub raw: String,
    pub item: Option<String>,
    pub target: Target,
    pub named: Option<Awaited>,
}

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
        over_limit: false,
    }
}

fn embeddable(
    conn: &rusqlite::Connection,
    host: &str,
    catalog: &Catalog,
) -> Result<(Vec<Candidate>, Vec<Candidate>)> {
    crate::store::refuse_unless_usable(conn)?;
    let attached: Vec<String> = crate::store::edges_to(conn, host)?
        .into_iter()
        .filter(|edge| edge.edge_type == ATTACHMENT_EDGE)
        .map(|edge| edge.from_id)
        .collect();
    let referenced: Vec<String> = crate::store::edges_from(conn, host)?
        .into_iter()
        .filter(|edge| edge.edge_type == LINK_EDGE && !attached.contains(&edge.to_id))
        .map(|edge| edge.to_id)
        .collect();
    Ok((
        candidates(conn, attached, catalog)?,
        candidates(conn, referenced, catalog)?,
    ))
}

fn candidates(
    conn: &rusqlite::Connection,
    ids: Vec<String>,
    catalog: &Catalog,
) -> Result<Vec<Candidate>> {
    let mut found: Vec<Candidate> = Vec::new();
    for id in ids {
        if found.iter().any(|held| held.id == id) {
            continue;
        }
        let held = crate::store::type_held(conn, &id)?;
        if held.is_some_and(|held| !catalog.matches(FILE_TYPE, &held)) {
            continue;
        }
        let Some(item) = super::lines::held_item(conn, &id)? else {
            continue;
        };
        if bytes_of(&item, catalog).is_none() {
            continue;
        }
        let paths: Vec<String> = state::bound_to_item(conn, &item.id)?
            .map(|bound| bound.path)
            .into_iter()
            .collect();
        let title = item
            .properties
            .get(fields::title_field(catalog, &item.r#type))
            .and_then(Value::as_str);
        found.push(Candidate::new(&item.id, title, paths));
    }
    Ok(found)
}

pub(super) fn shown_in(
    conn: &rusqlite::Connection,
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
    let (attached, referenced) = embeddable(conn, &host.id, catalog)?;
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
        let Some((name, by_name)) = read_as(embed) else {
            if let Embed::Spaced { path, .. } = embed
                && file_like(path)
            {
                shown.push(Shown {
                    raw,
                    item: None,
                    target: Target::Spaced,
                    named: None,
                });
            }
            continue;
        };
        if is_note(name) {
            continue;
        }
        let (item, target) = if by_name {
            (read(name, true), Target::Named(name.to_string()))
        } else {
            match joined(host_path, name) {
                None => (None, Target::Outside),
                Some(at) => (read(name, false), Target::At(at)),
            }
        };
        let target = if item.is_some() || target == Target::Outside || file_like(name) {
            Some(target)
        } else {
            Path::new(name)
                .extension()
                .is_some()
                .then_some(Target::Unknown)
        };
        if let Some(target) = target {
            shown.push(Shown {
                raw,
                item,
                named: (target != Target::Outside).then(|| Awaited {
                    name: name.to_string(),
                    by_name,
                }),
                target,
            });
        }
    }
    Ok(shown)
}

impl Folder {
    fn placed_at(&self, id: &str) -> Result<Option<String>> {
        Ok(self
            .placement(id)?
            .and_then(|edge| path_of(&edge).and_then(cleaned)))
    }

    fn own_paths(&self, id: &str) -> Result<Vec<String>> {
        let mut paths: Vec<String> = self.placed_at(id)?.into_iter().collect();
        paths.extend(state::bound_to_item(&*self.core.conn()?, id)?.map(|bound| bound.path));
        Ok(paths)
    }

    fn moved_by(&self, host: &Item, id: &str, named: &str) -> Result<bool> {
        let Some(placed) = self.placed_at(id)?.filter(|placed| !same(placed, named)) else {
            return Ok(false);
        };
        let conn = self.core.conn()?;
        let file = state::bound_to_item(&conn, id)?;
        let document = state::bound_to_item(&conn, &host.id)?;
        Ok(moves(&placed, file.as_ref(), document.as_ref(), named))
    }

    // folder-documents/embed-placement-follows
    fn shown_there(
        &self,
        (id, placed): (&str, &str),
        document: &Bound,
        shown: &HashMap<String, Vec<OnDisk>>,
    ) -> Result<bool> {
        let by_path = |embed: &&OnDisk| embed.named.as_ref().is_some_and(|named| !named.by_name);
        let mut by_path = shown.values().flatten().filter(by_path);
        if by_path.any(|embed| matches!(&embed.target, Target::At(at) if same(at, placed))) {
            return Ok(true);
        }
        let edges = self.core.edges_to(id)?;
        let conn = self.core.conn()?;
        for edge in edges.iter().filter(|edge| edge.edge_type == LINK_EDGE) {
            let other = state::bound_to_item(&conn, &edge.from_id)?
                .filter(|other| other.item_id != document.item_id);
            if other.and_then(|other| recorded_names(&other, placed, true)) == Some(true) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // Runs before the scan records the new text: it compares with the text recorded last.
    pub(super) fn place_by_text(
        &self,
        document: &Bound,
        (file, shown): (&Scanned, &HashMap<String, Vec<OnDisk>>),
        before: &[Bound],
        lists: &Lists,
        catalog: &Catalog,
        withheld: &Withheld,
    ) -> Result<()> {
        let here = shown.get(&file.key).into_iter().flatten();
        let nothing: Vec<&String> = here
            .filter(|embed| matches!(embed.target, Target::Nothing | Target::Unknown))
            .map(|embed| &embed.raw)
            .collect();
        if nothing.is_empty() || document.path == file.key && document.took(&file.hash) {
            return Ok(());
        }
        let Some(host) = self.core.get(&document.item_id)? else {
            return Ok(());
        };
        let body = file.document().body;
        let embeds = shown_in(&*self.core.conn()?, &host, &file.key, &body, catalog)?;
        for embed in embeds {
            let awaited = embed.named.filter(|_| nothing.contains(&&embed.raw));
            let (Some(id), Some(named)) = (embed.item, awaited) else {
                continue;
            };
            let named =
                place_named(&file.key, &named.name, named.by_name).and_then(|path| cleaned(&path));
            let (Some(named), Some(placed)) = (named, self.placed_at(&id)?) else {
                continue;
            };
            // As the scan found it: a person who moved the file as well has placed it.
            let now = state::bound_to_item(&*self.core.conn()?, &id)?;
            let at = before.iter().find(|bound| bound.item_id == id);
            if moves(&placed, at.or(now.as_ref()), Some(document), &named)
                && self.writes_at(lists, &named)
                && !self.shown_there((&id, &placed), document, shown)?
            {
                self.place(&id, &named, withheld)?;
            }
        }
        Ok(())
    }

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
            moves: bool,
        }
        let mut embedded = Embedded::default();
        let mut links: BTreeMap<String, Vec<Link>> = BTreeMap::new();
        let mut by_name: Vec<(&String, String, String, String, &Item)> = Vec::new();
        let mut shown_there: HashSet<String> = HashSet::new();
        for (host, host_path) in hosts {
            let body = host
                .properties
                .get(fields::body_field(catalog, &host.r#type))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let shown_here = shown_in(&*self.core.conn()?, host, host_path, body, catalog)?;
            for shown in shown_here {
                match (shown.item, shown.target) {
                    (Some(id), Target::At(path)) => {
                        let path = self
                            .own_paths(&id)?
                            .into_iter()
                            .find(|own| same(own, &path))
                            .unwrap_or(path);
                        let moves = self.moved_by(host, &id, &path)?;
                        if self.placed_at(&id)?.is_some_and(|at| same(&at, &path)) {
                            shown_there.insert(id.clone());
                        }
                        links.entry(id).or_default().push(Link {
                            path,
                            host: host_path.clone(),
                            raw: shown.raw,
                            moves,
                        });
                    }
                    (Some(id), Target::Named(name)) => {
                        by_name.push((host_path, shown.raw, id, name, host));
                    }
                    (None, Target::At(_) | Target::Named(_)) => {
                        embedded
                            .reports
                            .push(reported(host_path, unattached(&shown.raw)));
                    }
                    (None, Target::Unknown) => {}
                    (_, target) => {
                        embedded
                            .reports
                            .push(reported(host_path, reason(&shown.raw, &target)));
                    }
                }
            }
        }
        by_name.sort_by(|a, b| (a.0, &a.1, &a.2).cmp(&(b.0, &b.1, &b.2)));
        for (host_path, raw, id, name, host) in by_name {
            let (path, moves) = match self.placed_at(&id)? {
                Some(placed) if answers(&placed, &name) => (placed, false),
                Some(_) => {
                    let path = place_named(host_path, &name, true).unwrap_or_default();
                    (path.clone(), self.moved_by(host, &id, &path)?)
                }
                None => {
                    let bound =
                        state::bound_to_item(&*self.core.conn()?, &id)?.map(|bound| bound.path);
                    let linked: Vec<String> = links
                        .get(&id)
                        .map(|found| found.iter().map(|link| link.path.clone()).collect())
                        .unwrap_or_default();
                    let path = named(
                        host_path,
                        &name,
                        bound.iter().chain(&linked).map(String::as_str),
                    )
                    .or_else(|| place_named(host_path, &name, true));
                    (path.unwrap_or_default(), false)
                }
            };
            links.entry(id).or_default().push(Link {
                path,
                host: host_path.clone(),
                raw,
                moves,
            });
        }
        self.beside_documents(hosts, &links, members, catalog, &mut embedded)?;
        for (id, mut found) in links {
            found.sort_by(|a, b| (!a.moves, &a.path).cmp(&(!b.moves, &b.path)));
            let placed = self.placed_at(&id)?;
            // folder-documents/embed-placed-stays, folder-documents/embed-placement-follows
            let first = match &placed {
                Some(placed) if !found[0].moves || shown_there.contains(&id) => placed.clone(),
                _ => found[0].path.clone(),
            };
            for link in found.iter().filter(|link| !same(&link.path, &first)) {
                let at = match &placed {
                    Some(_) if is_beside(&first, &link.path) => continue,
                    Some(_) => format!("the file is at {first}"),
                    None => format!(
                        "another link names the same file at {first}, first in path order, where it is written"
                    ),
                };
                embedded.reports.push(reported(
                    &link.host,
                    format!("{} names {}, and {at}", link.raw, link.path),
                ));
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
            // folder-documents/embed-placed-stays
            let shown = self.core.edges_to(&id)?.iter().any(|edge| {
                edge.edge_type == LINK_EDGE && host_paths.contains_key(edge.from_id.as_str())
            });
            let path = match own.iter().find(|path| shown || beside(path)) {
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
                .filter(|host| !shown && !same(dir_of(host), dir_of(&path)))
            {
                embedded.reports.push(Flagged {
                    path: (*host).to_string(),
                    flag: "attachment",
                    reason: format!(
                        "{} is attached to this file and to another in another directory, and is written once, at {path}",
                        name_of(&path)
                    ),
                    item: None,
                    over_limit: false,
                });
            }
            if let Some(path) = cleaned(&path) {
                embedded.at.insert(id, path);
            }
        }
        Ok(())
    }
}
