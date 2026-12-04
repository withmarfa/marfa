//! What a conflicted copy's body names, read as a device reads the same body written to the original.
use std::collections::BTreeSet;

use marfa_rules::body::{self, Embed, Typed, is_id};
use marfa_rules::names::{self, folded, name_of};
use marfa_rules::resolve::{
    Candidate, FILE_TYPE, Pick, Referenced, Resolved, file_like, held, is_note, joined, pick,
    read_as, resolve_reference,
};
use serde_json::{Map, Value};

use super::rows::{self, Titles};
use super::{Item, is_hidden, parsed, title_key};
use crate::app::catalog::Catalog;
use crate::app::edges::{self, Named};
use crate::app::query::Reach;
use crate::app::refusal::Result;
use crate::app::unit::Unit;

// The copy and the original may both hold a title, so three rows show that two items do.
const TITLED_TO_SEE_AMBIGUITY: i64 = 3;
// A copy holds no placement, so two placed items are two items.
const PLACED_TO_SEE_AMBIGUITY: i64 = 2;

const REFERENCES: &str = "references";
const ATTACHED_TO: &str = "attached-to";
const IN_FOLDER: &str = "in-folder";

pub(crate) struct CopyLinks {
    pub named: Vec<String>,
    pub dropped: Vec<String>,
}

pub(crate) fn copy_links(
    unit: &Unit<'_, '_>,
    catalog: &Catalog,
    copy: &Item,
    original: &Item,
    base_body: Option<&str>,
) -> Result<CopyLinks> {
    let rules = &catalog.rules;
    let text_of = |item: &Item| -> Result<String> {
        Ok(parsed(&item.properties)?
            .get(rules.body_property(&item.type_id))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string())
    };
    let (own, held) = (text_of(copy)?, text_of(original)?);
    let texts = [own.as_str(), held.as_str(), base_body.unwrap_or_default()];
    let mut named = named_by_bodies(unit, catalog, copy, original, &texts)?.into_iter();
    let (own, held, base) = (
        named.next().unwrap_or_default(),
        named.next().unwrap_or_default(),
        named.next().unwrap_or_default(),
    );
    let mut dropped: Vec<String> = Vec::new();
    for id in held.into_iter().chain(base) {
        if !own.contains(&id) && !dropped.contains(&id) {
            dropped.push(id);
        }
    }
    Ok(CopyLinks {
        named: own,
        dropped,
    })
}

fn named_by_bodies(
    unit: &Unit<'_, '_>,
    catalog: &Catalog,
    copy: &Item,
    original: &Item,
    texts: &[&str],
) -> Result<Vec<Vec<String>>> {
    let read: Vec<_> = texts
        .iter()
        .map(|text| (body::body_links(text), body::embeds(text)))
        .collect();
    let silent = read
        .iter()
        .all(|(links, embeds)| links.is_empty() && embeds.is_empty());
    if silent || unit.caller.require_reach().is_err() {
        return Ok(vec![Vec::new(); texts.len()]);
    }
    let mut host = Host::of(unit, catalog, copy, original)?;
    let mut named = Vec::with_capacity(read.len());
    for (links, embeds) in read {
        let mut found: Vec<String> = Vec::new();
        let mut add = |id: Option<String>| {
            if let Some(id) = id
                && id != original.id
                && id != copy.id
                && !found.contains(&id)
            {
                found.push(id);
            }
        };
        for link in links {
            add(host.link(&link.target)?);
        }
        for embed in &embeds {
            add(host.embed(embed)?);
        }
        named.push(found);
    }
    Ok(named)
}

// The body is read as the original's, which the copy stands in for.
struct Host<'a, 't, 'c> {
    unit: &'a Unit<'t, 'c>,
    catalog: &'a Catalog,
    copy: &'a Item,
    original: &'a Item,
    own_title: Option<String>,
    reach: Reach,
    files: Reach,
    // A device asks the server's title lookup, which leaves out hidden types, and
    // also reads the titles it holds, which for a file leaves out none.
    listed: Option<Titles<'a>>,
    listed_files: Option<Titles<'a>>,
    read_files: Option<Titles<'a>>,
    paths: Vec<String>,
    referenced: Referenced,
    // The original's attached files, then the files it references.
    own_files: Option<(Vec<Candidate>, Vec<Candidate>)>,
}

impl<'a, 't, 'c> Host<'a, 't, 'c> {
    fn of(
        unit: &'a Unit<'t, 'c>,
        catalog: &'a Catalog,
        copy: &'a Item,
        original: &'a Item,
    ) -> Result<Self> {
        let tx = unit.tx();
        let reach = Reach::within_own(tx, &unit.caller, catalog)?;
        let listed = reach.narrowed(|type_id| !is_hidden(type_id));
        let is_file = |type_id: &str| catalog.rules.matches(FILE_TYPE, type_id);
        let files = reach.narrowed(is_file);
        let titles = |reach: &Reach| {
            (!reach.is_empty())
                .then(|| Titles::new(tx, reach, TITLED_TO_SEE_AMBIGUITY))
                .transpose()
        };
        let own_title = title_key(&catalog.rules, &copy.type_id, &parsed(&copy.properties)?);
        let mut host = Host {
            unit,
            catalog,
            copy,
            original,
            own_title,
            listed: titles(&listed)?,
            listed_files: titles(&listed.narrowed(is_file))?,
            read_files: titles(&files)?,
            reach,
            files,
            paths: Vec::new(),
            referenced: Referenced::default(),
            own_files: None,
        };
        if let Some(item) = host.live(&original.id)? {
            host.paths = host.paths_of(&item)?;
        }
        for item in host.targets(REFERENCES)? {
            let properties = parsed(&item.properties)?;
            let paths = host.paths_of(&item)?;
            host.referenced
                .add(&item.id, host.title(&item, &properties), &paths);
        }
        Ok(host)
    }

    fn live(&self, id: &str) -> Result<Option<Item>> {
        Ok(rows::by_id(self.unit.tx(), id)?.filter(|row| {
            matches!(row.state.as_str(), "active" | "archived")
                && self.unit.caller.may_read_item(&row.type_id, &row.source)
        }))
    }

    fn targets(&self, edge_type: &str) -> Result<Vec<Item>> {
        let original = self.original;
        if !self
            .unit
            .caller
            .may_read_edge_from(edge_type, &original.type_id, &original.source)
        {
            return Ok(Vec::new());
        }
        let mut found = Vec::new();
        for id in edges::targets_of(self.unit.tx(), &original.id, edge_type)? {
            found.extend(self.live(&id)?);
        }
        Ok(found)
    }

    fn paths_of(&self, item: &Item) -> Result<Vec<String>> {
        let caller = &self.unit.caller;
        if !caller.may_read_edge_from(IN_FOLDER, &item.type_id, &item.source) {
            return Ok(Vec::new());
        }
        edges::paths_of(self.unit.tx(), &item.id)
    }

    fn title<'p>(&self, item: &Item, properties: &'p Map<String, Value>) -> Option<&'p str> {
        properties
            .get(self.catalog.rules.title_property(&item.type_id))
            .and_then(Value::as_str)
    }

    fn placed(
        &self,
        reach: &Reach,
        named: Named,
        name: &str,
        files_only: bool,
    ) -> Result<Vec<String>> {
        if reach.is_empty() || !self.unit.caller.may_read_edge_type(IN_FOLDER) {
            return Ok(Vec::new());
        }
        edges::placed_as(
            self.unit.tx(),
            reach,
            named,
            &folded(name),
            files_only,
            PLACED_TO_SEE_AMBIGUITY,
        )
    }

    fn link(&mut self, target: &str) -> Result<Option<String>> {
        let typed = Typed::new(target);
        if typed.name.is_empty() {
            return Ok(None);
        }
        let among = (!is_id(&typed.name))
            .then(|| self.referenced.among(&typed))
            .flatten();
        let resolved = match among {
            Some(resolved) => resolved,
            None => resolve_reference(&typed, |text| {
                let referenced = (!is_id(text))
                    .then(|| self.referenced.named(text))
                    .flatten();
                match referenced {
                    Some(resolved) => Ok(resolved),
                    None => self.resolve(text),
                }
            })?,
        };
        Ok(match resolved {
            Resolved::Found { id, .. } => Some(id),
            _ => None,
        })
    }

    fn resolve(&mut self, text: &str) -> Result<Resolved> {
        let found = |id: &str| Resolved::Found {
            id: id.to_string(),
            r#type: None,
        };
        let original = &self.original.id;
        if is_id(text) {
            if text == self.copy.id || text == original {
                return Ok(found(original));
            }
            return Ok(match self.live(text)? {
                Some(item) => found(&item.id),
                None => Resolved::Unmatched,
            });
        }
        let name = text.trim();
        if name.is_empty() {
            return Ok(Resolved::Unmatched);
        }
        let mut holders: BTreeSet<String> = self
            .placed(&self.reach, Named::Any, name, false)?
            .into_iter()
            .collect();
        if let Some(key) = names::title_key(name) {
            if self.own_title.as_deref() == Some(key.as_str()) {
                holders.insert(original.clone());
            }
            if let Some(titles) = self.listed.as_mut() {
                for row in titles.of(&key)? {
                    holders.insert(if row.id == self.copy.id {
                        original.clone()
                    } else {
                        row.id
                    });
                }
            }
        }
        Ok(match holders.len() {
            0 => Resolved::Unmatched,
            1 => holders.first().map_or(Resolved::Unmatched, |id| found(id)),
            _ => Resolved::Ambiguous,
        })
    }

    fn candidate(&self, item: &Item) -> Result<Option<Candidate>> {
        if !self.catalog.rules.matches(FILE_TYPE, &item.type_id) {
            return Ok(None);
        }
        let properties = parsed(&item.properties)?;
        if !properties.get("blob_ref").is_some_and(Value::is_string) {
            return Ok(None);
        }
        Ok(Some(Candidate::new(
            &item.id,
            self.title(item, &properties),
            self.paths_of(item)?,
        )))
    }

    fn own_files(&self) -> Result<(Vec<Candidate>, Vec<Candidate>)> {
        let caller = &self.unit.caller;
        let mut attached = Vec::new();
        for id in edges::sources_of(self.unit.tx(), &self.original.id, ATTACHED_TO)? {
            let Some(item) = self.live(&id)? else {
                continue;
            };
            if caller.may_read_edge_from(ATTACHED_TO, &item.type_id, &item.source) {
                attached.extend(self.candidate(&item)?);
            }
        }
        let mut referenced = Vec::new();
        for item in self.targets(REFERENCES)? {
            if !attached.iter().any(|held| held.id == item.id) {
                referenced.extend(self.candidate(&item)?);
            }
        }
        Ok((attached, referenced))
    }

    // As many files of each way of naming it as `pick` needs to tell one from several.
    fn files_named(&mut self, name: &str, by_name: bool) -> Result<Vec<Candidate>> {
        let mut ids: BTreeSet<String> = BTreeSet::new();
        if !by_name {
            for at in self.paths.iter().filter_map(|host| joined(host, name)) {
                ids.extend(self.placed(&self.files, Named::WholePath, &at, true)?);
            }
        }
        let file = name_of(name.trim());
        ids.extend(self.placed(&self.files, Named::FileName, file, true)?);
        if let Some(key) = names::title_key(file)
            && let Some(titles) = self.read_files.as_mut()
        {
            ids.extend(
                titles
                    .of(&key)?
                    .into_iter()
                    .filter(|row| row.has_blob)
                    .map(|row| row.id),
            );
        }
        // A device has no copy to find: the body is the original's.
        ids.remove(&self.copy.id);
        let mut found = Vec::new();
        for id in ids {
            if let Some(item) = self.live(&id)? {
                found.extend(self.candidate(&item)?);
            }
        }
        Ok(found)
    }

    fn embed(&mut self, embed: &Embed) -> Result<Option<String>> {
        let Some((name, by_name)) = read_as(embed) else {
            return Ok(None);
        };
        if is_note(name) {
            return Ok(None);
        }
        let (attached, referenced) = match self.own_files.take() {
            Some(own) => own,
            None => self.own_files()?,
        };
        let own = held(&attached, &referenced, &self.paths, name, by_name);
        self.own_files = Some((attached, referenced));
        match own {
            Pick::One(id) => return Ok(Some(id)),
            Pick::Many => return Ok(None),
            Pick::None => {}
        }
        let candidates = self.files_named(name, by_name)?;
        let mut found: BTreeSet<String> = BTreeSet::new();
        match pick(&candidates, &self.paths, name, by_name) {
            Pick::One(id) => {
                found.insert(id);
            }
            Pick::Many => return Ok(None),
            Pick::None if !file_like(name) => return Ok(None),
            Pick::None => {}
        }
        // A file only the title lookup answers still counts against the one found here.
        if let Some(key) = names::title_key(name_of(name.trim()))
            && let Some(titles) = self.listed_files.as_mut()
        {
            found.extend(
                titles
                    .of(&key)?
                    .into_iter()
                    .filter(|row| row.has_blob && row.id != self.copy.id)
                    .map(|row| row.id),
            );
        }
        Ok(match found.len() {
            1 => found.pop_first(),
            _ => None,
        })
    }
}
