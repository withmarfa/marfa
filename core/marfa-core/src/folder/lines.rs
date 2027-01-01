use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{Connection, OptionalExtension};
use serde_json::{Map, Value};

use super::edge_types::{self, EdgeTypes};
use super::embeds::{self, ATTACHMENT_EDGE, OnDisk, Target};
use super::placement::is_beside;
use super::shown::MovedLines;
use super::state::{self, Awaited, Line};
use super::{
    FILE_TYPE, Folder, LINK_EDGE, PLACEMENT_EDGE, bytes_of, fields, local_admission_refusal,
};
use crate::body::resolve::{self, Names, Paths, Resolver};
use crate::model::{Edge, EdgeDraft, EdgeEdit, EdgeOp, Item};
use crate::{CoreError, Result};
use marfa_rules::body::{self as text, Typed, is_id};
use marfa_rules::catalog::Catalog;
use marfa_rules::catalog::{EdgeType, End, WrittenFrom};
use marfa_rules::names::name_of;
use marfa_rules::resolve::{Resolved, resolve_reference};

const LOOKED_UP: &str = "is looked up once the server can be asked";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Part {
    Whole,
    // The lines of the frontmatter alone, where a conflicted copy took the body.
    Front,
    // The links and embeds of a body, as edges of the conflicted copy that took it.
    Body,
    // Those of the text the server read the copy's edges from, to learn what they name. Nothing is queued.
    Known,
}

pub(super) struct EdgeWork {
    pub part: Part,
    pub path: String,
    pub item_id: String,
    // The file holds the bytes its record does.
    pub unchanged: bool,
    pub links: Vec<String>,
    pub front: Map<String, Value>,
    pub had_links: Vec<String>,
    pub had_embeds: Vec<String>,
    pub had_unattached: Vec<String>,
    pub had_lines: Vec<Line>,
    // The frontmatter as the record has it, where its edges were worked out.
    pub had_front: Option<Map<String, Value>>,
    pub held: String,
    // Asked for again, also where the record has them: what was refused, or never asked for.
    pub ask_again: BTreeSet<Line>,
    pub shown: Shown,
    pub names_original: bool,
    pub embeds: Vec<OnDisk>,
    pub refused_lookups: BTreeMap<String, String>,
}

// folder-documents/old-buffer-edges
#[derive(Default)]
pub(super) struct Shown {
    // None where what pulls wrote under the buffer's version line cannot be told.
    pub moved: Option<MovedLines>,
    pub dropped: BTreeSet<Line>,
    // folder-files/unproven-copy-lines-taken-out: refused at any version line.
    pub taken_from_copy: BTreeSet<Line>,
    // Why a change goes unsent where `moved` is None.
    pub unproven: Unsent,
    // folder-files/unproven-copy-lines-kept: a buffer naming a copy's original removes no line.
    pub adds_only: bool,
}

impl Shown {
    pub fn new_file() -> Shown {
        Shown {
            moved: Some(MovedLines::default()),
            ..Shown::default()
        }
    }

    fn unshown(&self, line: &Line) -> bool {
        self.adds_only || !super::shown::removable(self.moved.as_ref(), line)
    }

    fn taken_out(&self, line: &Line) -> bool {
        self.taken_from_copy.contains(line)
            || !super::shown::makeable(self.moved.as_ref(), &self.dropped, line)
    }

    pub(super) fn reason(&self, unsent: &[Unmade]) -> Option<String> {
        let why = match self.moved {
            _ if self.adds_only => Unsent::Original,
            Some(_) => Unsent::Changed,
            None => self.unproven,
        };
        why.flag(unsent)
    }
}

// A change a document makes that Marfa did not make, as a flag names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Unmade {
    Add(String),
    Remove(String),
    // What changes, and what the file sets it to.
    Set(String, String),
}

impl Unmade {
    pub(super) fn state(state: crate::model::ItemState) -> Unmade {
        Unmade::Set("the state".into(), state.as_str().into())
    }

    fn said(&self) -> String {
        match self {
            Unmade::Add(what) => format!("add {what}"),
            Unmade::Remove(what) => format!("remove {what}"),
            Unmade::Set(what, to) => format!("change {what} to {to}"),
        }
    }
}

// Why a change a document makes goes unsent, as the flag tells the person.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Unsent {
    // A pull or a save changed it under the version line the folder last wrote the file under.
    Changed,
    // The file carries the version line the folder last wrote it under, and the folder may not hold every file written under it.
    Unrecorded,
    // The file carries a version line below the one the folder last wrote it under.
    Behind,
    // The file carries no version line, or one the folder did not write it under.
    #[default]
    Unknown,
    // The file is bound to a conflicted copy and its ID line still names the original.
    Original,
}

impl Unsent {
    // `file_line` against `written`, the version line the folder last wrote the file under.
    pub(super) fn of(file_line: Option<i64>, written: Option<i64>) -> Unsent {
        match (file_line, written) {
            (Some(line), Some(written)) if line == written => Unsent::Unrecorded,
            (Some(line), Some(written)) if line < written => Unsent::Behind,
            _ => Unsent::Unknown,
        }
    }

    // folder-documents/unsent-flag-marfa, folder-documents/unsent-flag-text
    pub(super) fn flag(self, unmade: &[Unmade]) -> Option<String> {
        let (change, them) = match unmade.len() {
            0 => return None,
            1 => ("change", "it"),
            _ => ("changes", "them"),
        };
        let why = match self {
            Unsent::Changed => "it can't tell this file apart from an older copy of it",
            Unsent::Unrecorded => {
                "it doesn't have a full record of this version of the file, so it can't tell the file apart from an older copy of it"
            }
            Unsent::Behind => "this file is older than the item in Marfa",
            Unsent::Unknown => "it can't tell which version of the item this file shows",
            Unsent::Original => {
                "this file became a conflicted copy and still names the original item"
            }
        };
        let way_out = match self {
            Unsent::Changed | Unsent::Unrecorded => format!(
                "Make the {change} in Marfa, or edit the file's text, save, and make {them} again once the file updates."
            ),
            Unsent::Behind | Unsent::Unknown | Unsent::Original => {
                format!("Make the {change} in Marfa.")
            }
        };
        let said: Vec<String> = unmade.iter().map(Unmade::said).collect();
        Some(format!(
            "Marfa didn't {}, because {why}. {way_out}",
            listed(&said)
        ))
    }
}

fn listed(said: &[String]) -> String {
    match said {
        [] => String::new(),
        [one] => one.clone(),
        [one, two] => format!("{one} or {two}"),
        [rest @ .., last] => format!("{}, or {last}", rest.join(", ")),
    }
}

impl EdgeWork {
    // folder-documents/edge-line-untouched
    fn untouched(&self, group: &Group<'_>, recorded: &[String]) -> bool {
        let shown = self.had_front.as_ref().and_then(|had| had.get(&group.name));
        shown.is_some()
            && !stood_down(&self.held, &group.name)
            && shown == self.front.get(&group.name)
            // A refused move leaves the line's earlier item in the record. An embed asked for again is in no line.
            && !self.ask_again.iter().any(|line| {
                line.edge_type == group.edge_type.id
                    && line.end == group.end
                    && !recorded.contains(&line.other)
                    && !self.had_embeds.contains(&line.other)
            })
            && matches!(&group.typed, Some(Ok(names)) if names.len() == recorded.len())
    }

    pub fn leave_body(&mut self) {
        self.part = Part::Front;
        self.links.clear();
        self.embeds.clear();
        self.had_links.clear();
        self.had_embeds.clear();
        self.had_unattached.clear();
    }

    pub fn lookup_names(&self, types: &EdgeTypes) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        let mut take = |typed: Typed| {
            names.push(typed.name);
            names.push(typed.raw);
        };
        self.links
            .iter()
            .map(|raw| Typed::new(raw))
            .for_each(&mut take);
        for (key, value) in &self.front {
            if types.named(key).is_none() {
                continue;
            }
            if let Ok(typed) = edge_types::typed(value) {
                typed.into_iter().for_each(&mut take);
            }
        }
        names.retain(|name| {
            !self
                .refused_lookups
                .contains_key(&marfa_rules::names::folded(name.trim()))
        });
        names
    }
}

pub(super) struct Outcome {
    pub links: Vec<String>,
    pub embedded: Vec<String>,
    // The writes the body's links and embeds asked for.
    pub linked: Vec<String>,
    pub unattached: Vec<String>,
    pub lines: Vec<Line>,
    pub held: Option<super::Hold>,
    pub refused: Vec<(Line, CoreError)>,
    pub embeds: Vec<String>,
    pub awaited: Vec<Awaited>,
    pub refused_lookups: BTreeMap<String, String>,
    pub unmatched: bool,
    // folder-documents/old-buffer-edges-flagged
    pub unsent: Option<String>,
}

struct Unresolved<'w> {
    known: &'w BTreeMap<String, String>,
    waiting: bool,
    unmatched: bool,
    refused: BTreeMap<String, String>,
}

pub(super) struct BoundFiles;

impl Paths for BoundFiles {
    fn every(&self, conn: &Connection) -> Result<Vec<(String, String)>> {
        state::bound_paths(conn)
    }

    fn of(&self, conn: &Connection, id: &str) -> Result<Vec<String>> {
        Ok(state::bound_to_item(conn, id)?
            .map(|bound| bound.path)
            .into_iter()
            .collect())
    }
}

type Written = (Vec<(String, Value)>, Vec<Line>);

fn settled(
    resolved: Resolved,
    raw: &str,
    name: &str,
    reasons: &mut Vec<String>,
    unresolved: &mut Unresolved<'_>,
) -> Option<(String, Option<String>)> {
    let why = match resolved {
        Resolved::Found { id, r#type } => return Some((id, r#type)),
        Resolved::Unmatched => {
            unresolved.unmatched = true;
            "matches no item".to_string()
        }
        Resolved::Ambiguous => {
            unresolved.unmatched = true;
            "matches more than one item; name one by its id, [[<id>]]".to_string()
        }
        Resolved::Waiting => {
            unresolved.waiting = true;
            LOOKED_UP.to_string()
        }
        Resolved::Unanswered(why) => {
            format!("could not be looked up ({why}); name it by its id, [[<id>]]")
        }
    };
    reasons.push(format!("[[{raw}]] in its {name} {why}"));
    None
}

// Each reason that holds an edge line calls it "its <name> line".
fn stood_down(held: &str, name: &str) -> bool {
    held.contains(&format!("its {name} line"))
}

struct Group<'t> {
    name: String,
    edge_type: &'t EdgeType,
    end: End,
    typed: Option<std::result::Result<Vec<Typed>, String>>,
}

fn front_groups<'t>(
    front: &Map<String, Value>,
    types: &'t EdgeTypes,
    reasons: &mut Vec<String>,
) -> BTreeMap<(String, End), Group<'t>> {
    let mut groups = BTreeMap::new();
    for (key, value) in front {
        let Some((def, end)) = types.named(key) else {
            continue;
        };
        if def.written_from == WrittenFrom::None {
            reasons.push(if def.id == PLACEMENT_EDGE {
                format!("its {key} line is not read: a file's place in the folder is where it sits")
            } else {
                format!(
                    "its {key} line is not read: no file writes {} edges",
                    def.id
                )
            });
            continue;
        }
        groups.insert(
            (def.id.clone(), end),
            Group {
                name: key.clone(),
                edge_type: def,
                end,
                typed: Some(edge_types::typed(value)),
            },
        );
    }
    groups
}

struct Planned {
    op: EdgeOp,
    effect: Effect,
    // A link or an embed of the body asks for it, not a line of the frontmatter.
    linked: bool,
}

enum Effect {
    Created(Line),
    Moved {
        refused: Line,
        group: usize,
        to: String,
        from: String,
    },
    Removed(Option<Line>),
}

impl Folder {
    fn carries(&self, id: &str, catalog: &Catalog) -> Result<Option<bool>> {
        Ok(self
            .core
            .get(id)?
            .map(|item| !catalog.matches(FILE_TYPE, &item.r#type)))
    }

    pub(super) fn writer_of(
        &self,
        edge: &Edge,
        types: &EdgeTypes,
        catalog: &Catalog,
    ) -> Result<Option<(String, End)>> {
        let Some(def) = types.get(&edge.edge_type) else {
            return Ok(None);
        };
        let Some(named) = def.written_from.end() else {
            return Ok(None);
        };
        let at = |end: End| match end {
            End::From => edge.from_id.clone(),
            End::To => edge.to_id.clone(),
        };
        if self.carries(&at(named), catalog)? != Some(false) {
            return Ok(Some((at(named), named)));
        }
        let other = named.other();
        if def.name_at(other).is_none() || self.carries(&at(other), catalog)? == Some(false) {
            return Ok(None);
        }
        Ok(Some((at(other), other)))
    }

    pub(super) fn edges_at(&self, id: &str) -> Result<Vec<Edge>> {
        let mut edges = self.core.edges_from(id)?;
        for edge in self.core.edges_to(id)? {
            if !edges.iter().any(|held| held.id == edge.id) {
                edges.push(edge);
            }
        }
        Ok(edges)
    }

    pub(super) fn written_ends(
        &self,
        item: &Item,
        types: &EdgeTypes,
        catalog: &Catalog,
        recorded: &[Line],
    ) -> Result<Vec<String>> {
        let mut ends = Vec::new();
        for edge in self.edges_at(&item.id)? {
            if let Some(end) = self.writes(&item.id, &edge, types, catalog, recorded)? {
                ends.push(match end {
                    End::From => edge.to_id,
                    End::To => edge.from_id,
                });
            }
        }
        Ok(ends)
    }

    fn writes(
        &self,
        item_id: &str,
        edge: &Edge,
        types: &EdgeTypes,
        catalog: &Catalog,
        recorded: &[Line],
    ) -> Result<Option<End>> {
        let Some((writer, end)) = self.writer_of(edge, types, catalog)? else {
            return Ok(None);
        };
        if writer == item_id {
            return Ok(Some(end));
        }
        let mine = end.other();
        let other = match mine {
            End::From => &edge.to_id,
            End::To => &edge.from_id,
        };
        let typed_here = recorded.iter().any(|line| {
            line.edge_type == edge.edge_type && line.end == mine && &line.other == other
        });
        Ok((typed_here && self.carries(&writer, catalog)?.is_none()).then_some(mine))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn lines_for(
        &self,
        item: &Item,
        types: &EdgeTypes,
        catalog: &Catalog,
        names: &Names,
        typed: Option<&Map<String, Value>>,
        (body_links, embedded_outside): (&[String], &[String]),
        recorded: &[Line],
    ) -> Result<Written> {
        let mut grouped: BTreeMap<String, (bool, Vec<String>)> = BTreeMap::new();
        let mut written = Vec::new();
        for edge in self.edges_at(&item.id)? {
            let Some(end) = self.writes(&item.id, &edge, types, catalog, recorded)? else {
                continue;
            };
            let Some(def) = types.get(&edge.edge_type) else {
                continue;
            };
            let other = match end {
                End::From => edge.to_id.clone(),
                End::To => edge.from_id.clone(),
            };
            if edge.edge_type == LINK_EDGE && end == End::From && body_links.contains(&other) {
                continue;
            }
            if edge.edge_type == ATTACHMENT_EDGE
                && end == End::To
                && embedded_outside.contains(&other)
            {
                continue;
            }
            let Some(name) = def.name_at(end) else {
                continue;
            };
            let as_typed = match typed.and_then(|typed| typed.get(name)) {
                Some(value) => {
                    let mut kept = None;
                    for typed in edge_types::typed(value).unwrap_or_default() {
                        if resolve::answers_to(
                            &*self.core.conn()?,
                            catalog,
                            &BoundFiles,
                            &typed.name,
                            &other,
                        )? {
                            kept = Some(typed.raw);
                            break;
                        }
                    }
                    kept
                }
                None => None,
            };
            if as_typed.is_none()
                && !self
                    .writer_of(&edge, types, catalog)?
                    .is_some_and(|(writer, _)| writer == item.id)
            {
                written.push(Line {
                    edge_type: def.id.clone(),
                    end,
                    other,
                });
                continue;
            }
            let shown = match as_typed {
                Some(text) => text,
                None => self.shown_as(&other, catalog, names)?,
            };
            let entry = grouped
                .entry(name.to_string())
                .or_insert((def.one_at(end), Vec::new()));
            entry.1.push(text::render_link(&shown));
            written.push(Line {
                edge_type: def.id.clone(),
                end,
                other,
            });
        }
        let lines = grouped
            .into_iter()
            .map(|(name, (one, mut shown))| {
                let value = if one && shown.len() == 1 {
                    Value::String(shown.remove(0))
                } else {
                    Value::Array(shown.into_iter().map(Value::String).collect())
                };
                (name, value)
            })
            .collect();
        written.sort();
        Ok((lines, written))
    }

    fn title_or_id(&self, id: &str, catalog: &Catalog) -> Result<String> {
        Ok(self
            .core
            .get(id)?
            .and_then(|item| {
                item.properties
                    .get(fields::title_field(catalog, &item.r#type))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|title| !title.is_empty())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| id.to_string()))
    }

    fn shown_as(&self, id: &str, catalog: &Catalog, names: &Names) -> Result<String> {
        let Some(item) = self.core.get(id)? else {
            return Ok(id.to_string());
        };
        let title = item
            .properties
            .get(fields::title_field(catalog, &item.r#type))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        let alone = names
            .of(title)
            .is_some_and(|ids| ids.len() == 1 && ids.contains(id));
        let writable =
            !title.is_empty() && !is_id(title) && !title.contains(['[', ']', '|', '#', '\n']);
        Ok(if alone && writable {
            title.to_string()
        } else {
            id.to_string()
        })
    }

    pub(super) fn queue_edges(
        &self,
        work: &EdgeWork,
        types: &EdgeTypes,
        catalog: &Catalog,
        resolver: &mut Resolver<'_>,
        queued: &mut Vec<String>,
        mut removals: Option<&mut Vec<Line>>,
    ) -> Result<Outcome> {
        let item_id = work.item_id.as_str();
        let mut reasons: Vec<String> = Vec::new();
        let mut refused: Vec<(Line, CoreError)> = Vec::new();
        let mut unresolved = Unresolved {
            known: &work.refused_lookups,
            waiting: false,
            unmatched: false,
            refused: BTreeMap::new(),
        };
        let line_of = |edge_type: &str, end: End, other: &str| Line {
            edge_type: edge_type.to_string(),
            end,
            other: other.to_string(),
        };

        let edges = self.edges_at(item_id)?;
        let references: Vec<&Edge> = edges
            .iter()
            .filter(|edge| edge.edge_type == LINK_EDGE && edge.from_id == item_id)
            .collect();
        let mut named: Vec<String> = Vec::new();
        let mut awaiting: BTreeSet<String> = BTreeSet::new();
        let mut links_resolved = true;
        let links = if removals.is_some() {
            &[][..]
        } else {
            &work.links[..]
        };
        let standing: Vec<String> = references.iter().map(|edge| edge.to_id.clone()).collect();
        for raw in links {
            let typed = Typed::new(raw);
            let recorded = recorded(&*self.core.conn()?, item_id, "link", raw, &standing)?;
            let resolved = match recorded {
                Some(id) => Resolved::Found { id, r#type: None },
                None => resolve_reference(&typed, |text| {
                    self.resolve_typed(
                        text,
                        &references,
                        &|edge| edge.to_id.clone(),
                        catalog,
                        resolver,
                        &mut unresolved,
                    )
                })?,
            };
            match settled(resolved, raw, "body", &mut reasons, &mut unresolved) {
                Some((id, _)) if id == item_id => {}
                Some((id, _)) => {
                    // A pull records a link that names an item before any edge of it.
                    if work.held.contains(&format!("[[{raw}]] in its body")) {
                        awaiting.insert(id.clone());
                    }
                    if !named.contains(&id) {
                        named.push(id);
                    }
                }
                None => links_resolved = false,
            }
        }

        let mut embedded: Vec<String> = Vec::new();
        let mut embed_reasons: Vec<String> = Vec::new();
        let mut awaited: Vec<Awaited> = Vec::new();
        let mut by_path: Vec<Option<Option<String>>> = Vec::new();
        for embed in &work.embeds {
            by_path.push(match &embed.target {
                Target::At(path) => self.embedded_item(path, catalog)?,
                _ => None,
            });
        }
        for (OnDisk { raw, target, named }, found) in work.embeds.iter().zip(&by_path) {
            let own = match (target, found) {
                (Target::At(path), Some(Some(there))) => self
                    .numbered_away(item_id, raw, (path, there), &standing)?
                    .filter(|id| !by_path.contains(&Some(Some(id.clone())))),
                _ => None,
            };
            let item = own.map(Some).or_else(|| found.clone());
            match (item, target) {
                (Some(Some(id)), _) if !embedded.contains(&id) => embedded.push(id),
                (Some(_), _) => {}
                (None, Target::Outside) => embed_reasons.push(embeds::reason(raw, target)),
                (None, _) => {
                    if *target != Target::Unknown {
                        links_resolved = false;
                        embed_reasons.push(embeds::reason(raw, target));
                    }
                    awaited.extend(named.clone().filter(|named| !awaited.contains(named)));
                }
            }
        }
        embedded.retain(|id| id != item_id);
        let attach: Vec<String> = {
            // folder-documents/embed-attachment-left
            let known = |id: &String| {
                work.had_embeds.contains(id)
                    || work.unchanged && standing.contains(id) && !named.contains(id)
            };
            let new: Vec<String> = embedded
                .iter()
                .filter(|id| !known(id) || work.had_unattached.contains(id))
                .cloned()
                .collect();
            if removals.is_some() || new.is_empty() {
                Vec::new()
            } else {
                let settings = self.settings()?;
                let held = self.core.held_among(&*self.holds_by(&settings)?, &new)?;
                new.into_iter().filter(|id| !held.contains(id)).collect()
            }
        };

        let mut groups = front_groups(&work.front, types, &mut reasons);
        let recorded_keys: BTreeSet<(String, End)> = work
            .had_lines
            .iter()
            .map(|line| (line.edge_type.clone(), line.end))
            .collect();
        let mut wanted_keys = recorded_keys;
        if !work.links.is_empty()
            || !work.had_links.is_empty()
            || !work.embeds.is_empty()
            || !work.had_embeds.is_empty()
        {
            wanted_keys.insert((LINK_EDGE.to_string(), End::From));
        }
        if !attach.is_empty() {
            wanted_keys.insert((ATTACHMENT_EDGE.to_string(), End::To));
        }
        for (edge_type, end) in wanted_keys {
            let Some(def) = types.get(&edge_type) else {
                continue;
            };
            let Some(name) = def.name_at(end) else {
                continue;
            };
            groups.entry((edge_type, end)).or_insert_with(|| Group {
                name: name.to_string(),
                edge_type: def,
                end,
                typed: None,
            });
        }

        let mut unattached: Vec<String> = Vec::new();
        let mut had_links = work.had_links.clone();
        let mut lines: Vec<Line> = Vec::new();
        let mut kept: BTreeSet<Line> = BTreeSet::new();
        let mut unmade: BTreeSet<Line> = BTreeSet::new();
        let mut batch: Vec<Planned> = Vec::new();
        let mut shown_by_group: Vec<(String, End, Vec<String>)> = Vec::new();
        for ((edge_type, end), group) in &groups {
            let (edge_type, end) = (edge_type.as_str(), *end);
            let other_of = |edge: &Edge| match end {
                End::From => edge.to_id.clone(),
                End::To => edge.from_id.clone(),
            };
            let current: Vec<&Edge> = edges
                .iter()
                .filter(|edge| {
                    edge.edge_type == edge_type
                        && match end {
                            End::From => edge.from_id == item_id,
                            End::To => edge.to_id == item_id,
                        }
                })
                .collect();
            let recorded: Vec<String> = work
                .had_lines
                .iter()
                .filter(|line| line.edge_type == edge_type && line.end == end)
                .map(|line| line.other.clone())
                .collect();
            let untouched = work.untouched(group, &recorded);
            let desired = if untouched {
                Some(recorded.clone())
            } else {
                self.desired(
                    group,
                    item_id,
                    &current,
                    &other_of,
                    catalog,
                    resolver,
                    &mut reasons,
                    &mut unresolved,
                )?
            };
            let links_group = edge_type == LINK_EDGE && end == End::From;
            let embeds_group = edge_type == ATTACHMENT_EDGE && end == End::To;
            if removals.is_some() && (links_group || embeds_group) {
                continue;
            }
            let Some(desired) = desired else {
                if embeds_group {
                    unattached.clone_from(&attach);
                }
                lines.extend(recorded.into_iter().map(|other| Line {
                    edge_type: edge_type.to_string(),
                    end,
                    other,
                }));
                if links_group {
                    links_resolved = false;
                    named.retain(|id| work.had_links.contains(id));
                    embedded.retain(|id| work.had_embeds.contains(id));
                }
                continue;
            };
            let mut wanted: Vec<String> = desired.clone();
            let mut had: Vec<String> = recorded.clone();
            if links_group {
                for id in named.iter().chain(&embedded) {
                    if !wanted.contains(id) {
                        wanted.push(id.clone());
                    }
                }
                had.extend(work.had_links.iter().chain(&work.had_embeds).cloned());
            }
            let shown = desired;
            if embeds_group {
                for id in &attach {
                    if !wanted.contains(id) {
                        wanted.push(id.clone());
                    }
                }
            }
            let held: Vec<String> = current.iter().map(|edge| other_of(edge)).collect();
            // folder-documents/edge-removed-stays
            let gone = |id: &String| {
                let in_body = links_group && (named.contains(id) || embedded.contains(id));
                (work.unchanged && had.contains(id) && !awaiting.contains(id)
                    || untouched && recorded.contains(id) && !in_body)
                    && !work.ask_again.contains(&line_of(edge_type, end, id))
            };
            let adds: Vec<&String> = wanted
                .iter()
                .filter(|id| !held.contains(id) && !gone(id))
                .filter(|id| {
                    let line = line_of(edge_type, end, id);
                    let taken_out =
                        !embeds_group && shown.contains(id) && work.shown.taken_out(&line);
                    if taken_out {
                        unmade.insert(line);
                    }
                    !taken_out
                })
                .collect();
            let may_remove = !links_group || links_resolved;
            let unshown = |other: &str| {
                !embeds_group
                    && recorded.iter().any(|shown| shown == other)
                    && work.shown.unshown(&line_of(edge_type, end, other))
            };
            let droppable =
                |other: &String| may_remove && had.contains(other) && !wanted.contains(other);
            // A line taken out stays known, so that its edge is removed once every link resolves.
            if !may_remove {
                let taken_out = |id: &&String| !shown.contains(id) && !unshown(id);
                had_links.extend(recorded.iter().filter(taken_out).cloned());
            }
            let mut removes: Vec<&Edge> = Vec::new();
            for edge in current.iter().copied() {
                let other = other_of(edge);
                if !droppable(&other) {
                    continue;
                }
                if unshown(&other) {
                    kept.insert(line_of(edge_type, end, &other));
                } else {
                    removes.push(edge);
                }
            }
            let draft = |other: &str| match end {
                End::From => EdgeDraft {
                    from_id: item_id.to_string(),
                    to_id: other.to_string(),
                    edge_type: edge_type.to_string(),
                    ..Default::default()
                },
                End::To => EdgeDraft {
                    from_id: other.to_string(),
                    to_id: item_id.to_string(),
                    edge_type: edge_type.to_string(),
                    ..Default::default()
                },
            };
            let moves = group.edge_type.one_at(end) && adds.len() == 1 && !current.is_empty();
            if removals.is_some() {
                if !moves {
                    for edge in removes {
                        batch.push(Planned {
                            op: EdgeOp::Delete(edge.id.clone()),
                            effect: Effect::Removed(Some(line_of(edge_type, end, &other_of(edge)))),
                            linked: false,
                        });
                    }
                }
                continue;
            }
            if moves && adds.len() == 1 && !current.is_empty() {
                let Some(old) = current
                    .iter()
                    .find(|edge| droppable(&other_of(edge)) && !unshown(&other_of(edge)))
                    .copied()
                else {
                    if current.iter().any(|edge| droppable(&other_of(edge))) {
                        unmade.insert(line_of(edge_type, end, adds[0]));
                        lines.extend(recorded.into_iter().map(|other| Line {
                            edge_type: edge_type.to_string(),
                            end,
                            other,
                        }));
                        continue;
                    }
                    let held = self.title_or_id(&other_of(current[0]), catalog)?;
                    reasons.push(format!(
                        "its {} line names another item, and this one already has [[{held}]] from elsewhere, which the file has not shown yet; take the line out to see it",
                        group.name
                    ));
                    lines.extend(recorded.into_iter().map(|other| Line {
                        edge_type: edge_type.to_string(),
                        end,
                        other,
                    }));
                    continue;
                };
                let moved = draft(adds[0]);
                let edit = EdgeEdit {
                    properties: old.properties.clone(),
                    base_version: Some(old.version),
                    from_id: (end == End::To).then_some(moved.from_id),
                    to_id: (end == End::From).then_some(moved.to_id),
                };
                batch.push(Planned {
                    op: EdgeOp::Update {
                        id: old.id.clone(),
                        edit,
                    },
                    effect: Effect::Moved {
                        refused: line_of(edge_type, end, adds[0]),
                        group: shown_by_group.len(),
                        to: adds[0].clone(),
                        from: other_of(old),
                    },
                    linked: false,
                });
                removes.retain(|edge| edge.id != old.id);
            } else {
                for other in adds {
                    batch.push(Planned {
                        op: EdgeOp::Create(draft(other)),
                        effect: Effect::Created(line_of(edge_type, end, other)),
                        linked: (links_group || embeds_group) && !shown.contains(other),
                    });
                }
            }
            for edge in removes {
                batch.push(Planned {
                    op: EdgeOp::Delete(edge.id.clone()),
                    effect: Effect::Removed(None),
                    linked: links_group && !recorded.contains(&other_of(edge)),
                });
            }
            shown_by_group.push((edge_type.to_string(), end, shown));
        }

        if work.part == Part::Known {
            batch.clear();
            unattached = attach;
        }
        let mut linked = Vec::new();
        if !batch.is_empty() {
            let (ops, effects): (Vec<EdgeOp>, Vec<(Effect, bool)>) = batch
                .into_iter()
                .map(|planned| (planned.op, (planned.effect, planned.linked)))
                .unzip();
            let results = self.core.queue_edge_ops(&ops, local_admission_refusal)?;
            for ((effect, by_body), result) in effects.into_iter().zip(results) {
                if by_body && let Ok(Some(written)) = &result {
                    linked.push(written.id.clone());
                }
                match (effect, result) {
                    (Effect::Created(line), Err(error)) => {
                        refused.push((line, error));
                    }
                    (
                        Effect::Moved {
                            refused: line,
                            group,
                            to,
                            from,
                        },
                        Err(error),
                    ) => {
                        refused.push((line, error));
                        for shown in &mut shown_by_group[group].2 {
                            if *shown == to {
                                shown.clone_from(&from);
                            }
                        }
                    }
                    (Effect::Removed(_), Err(error)) => return Err(error),
                    (Effect::Removed(line), Ok(written)) => {
                        queued.extend(written.map(|write| write.id));
                        if let (Some(line), Some(removed)) = (line, removals.as_deref_mut()) {
                            removed.push(line);
                        }
                    }
                    (_, Ok(written)) => queued.extend(written.map(|write| write.id)),
                }
            }
        }
        for (edge_type, end, shown) in shown_by_group {
            lines.extend(shown.into_iter().map(|other| Line {
                edge_type: edge_type.clone(),
                end,
                other,
            }));
        }

        let kept_too = |mut found: Vec<String>, had: &[String]| {
            if !links_resolved {
                for id in had {
                    if !found.contains(id) {
                        found.push(id.clone());
                    }
                }
            }
            found
        };
        let links = kept_too(named, &had_links);
        let embedded = kept_too(embedded, &work.had_embeds);
        let mut unsent = Vec::new();
        let removed = kept
            .iter()
            .map(|line| (line, Unmade::Remove as fn(String) -> Unmade));
        let added = unmade
            .iter()
            .map(|line| (line, Unmade::Add as fn(String) -> Unmade));
        for (line, unmade) in removed.chain(added) {
            let title = self.title_or_id(&line.other, catalog)?;
            if line.edge_type == LINK_EDGE {
                unsent.push(unmade(format!("the link to “{title}”")));
                continue;
            }
            let name = types
                .get(&line.edge_type)
                .and_then(|def| def.name_at(line.end))
                .unwrap_or(line.edge_type.as_str());
            unsent.push(unmade(format!("the “{name}” link to “{title}”")));
        }
        lines.extend(kept);
        lines.sort();
        lines.dedup();
        let held = (!reasons.is_empty()).then(|| {
            let reasons = reasons.join("; ");
            if unresolved.waiting {
                super::Hold::EdgesWaiting(reasons)
            } else {
                super::Hold::Edges(reasons)
            }
        });
        Ok(Outcome {
            links,
            embedded,
            linked,
            unattached,
            lines,
            held,
            refused,
            embeds: embed_reasons,
            awaited,
            refused_lookups: unresolved.refused,
            unmatched: unresolved.unmatched,
            unsent: work.shown.reason(&unsent),
        })
    }

    // folder-documents/embed-numbered-kept
    fn numbered_away(
        &self,
        item_id: &str,
        raw: &str,
        (path, there): (&str, &str),
        standing: &[String],
    ) -> Result<Option<String>> {
        let conn = self.core.conn()?;
        let Some(id) = recorded(&conn, item_id, "embed", raw, standing)? else {
            return Ok(None);
        };
        // Otherwise a person saved the file there in place of the one the embed named.
        let others = |edge: &Edge| edge.edge_type == LINK_EDGE && edge.from_id != item_id;
        if !crate::store::edges_to(&conn, there)?.iter().any(others) {
            return Ok(None);
        }
        // By name alone: a wiki embed finds the nearest file of its name in any directory.
        Ok(state::bound_to_item(&conn, &id)?
            .filter(|bound| is_beside(name_of(&bound.path), name_of(path)))
            .map(|_| id))
    }

    fn embedded_item(&self, path: &str, catalog: &Catalog) -> Result<Option<Option<String>>> {
        let Some(bound) = state::bound_at(&*self.core.conn()?, path)? else {
            return Ok(None);
        };
        Ok(Some(
            self.core
                .get(&bound.item_id)?
                .filter(|item| bytes_of(item, catalog).is_some())
                .map(|item| item.id),
        ))
    }

    pub(super) fn own_edges(
        &self,
        front: &Map<String, Value>,
        types: &EdgeTypes,
        catalog: &Catalog,
        resolver: &mut Resolver<'_>,
    ) -> Result<Vec<(End, String, String)>> {
        let mut reasons = Vec::new();
        let known = BTreeMap::new();
        let mut unresolved = Unresolved {
            known: &known,
            waiting: false,
            unmatched: false,
            refused: BTreeMap::new(),
        };
        let mut edges = Vec::new();
        for ((edge_type, end), group) in &front_groups(front, types, &mut reasons) {
            let other_of = |edge: &Edge| match end {
                End::From => edge.to_id.clone(),
                End::To => edge.from_id.clone(),
            };
            let desired = self.desired(
                group,
                "",
                &[],
                &other_of,
                catalog,
                resolver,
                &mut reasons,
                &mut unresolved,
            )?;
            for other in desired.into_iter().flatten() {
                edges.push((*end, edge_type.clone(), other));
            }
        }
        Ok(edges)
    }

    #[allow(clippy::too_many_arguments)]
    fn desired(
        &self,
        group: &Group<'_>,
        item_id: &str,
        current: &[&Edge],
        other_of: &dyn Fn(&Edge) -> String,
        catalog: &Catalog,
        resolver: &mut Resolver<'_>,
        reasons: &mut Vec<String>,
        unresolved: &mut Unresolved<'_>,
    ) -> Result<Option<Vec<String>>> {
        let name = &group.name;
        let texts = match &group.typed {
            None => return Ok(Some(Vec::new())),
            Some(Err(why)) => {
                reasons.push(format!("its {name} line changes nothing: {why}"));
                return Ok(None);
            }
            Some(Ok(texts)) => texts,
        };
        let mut found: Vec<(String, Option<String>)> = Vec::new();
        let mut stood_down = false;
        for typed in texts {
            let raw = &typed.raw;
            let resolved = resolve_reference(typed, |text| {
                self.resolve_typed(text, current, other_of, catalog, resolver, unresolved)
            })?;
            let Some((id, r#type)) =
                settled(resolved, raw, &format!("{name} line"), reasons, unresolved)
            else {
                stood_down = true;
                continue;
            };
            if id == item_id {
                reasons.push(format!("its {name} line names this file's own item"));
                stood_down = true;
                continue;
            }
            if !found.iter().any(|(held, _)| held == &id) {
                found.push((id, r#type));
            }
        }
        if stood_down {
            return Ok(None);
        }
        if group.edge_type.one_at(group.end) && found.len() > 1 {
            reasons.push(format!(
                "its {name} line names {} items, and an item is {name} one at most",
                found.len()
            ));
            return Ok(None);
        }
        if let Some(written) = group.edge_type.written_from.end()
            && group.end != written
        {
            let belongs = group
                .edge_type
                .name_at(written)
                .unwrap_or(&group.edge_type.id);
            for (id, r#type) in &found {
                if r#type
                    .as_deref()
                    .is_some_and(|r#type| !catalog.matches(FILE_TYPE, r#type))
                {
                    let title = self.title_or_id(id, catalog)?;
                    reasons.push(format!(
                        "its {name} line is at the wrong end: [[{title}]]'s own file writes it, as {belongs}"
                    ));
                    return Ok(None);
                }
            }
        }
        Ok(Some(found.into_iter().map(|(id, _)| id).collect()))
    }

    fn resolve_typed(
        &self,
        text: &str,
        current: &[&Edge],
        other_of: &dyn Fn(&Edge) -> String,
        catalog: &Catalog,
        resolver: &mut Resolver<'_>,
        unresolved: &mut Unresolved<'_>,
    ) -> Result<Resolved> {
        let others: Vec<String> = current.iter().map(|edge| other_of(edge)).collect();
        if let Some(resolved) =
            resolve::existing(&*self.core.conn()?, catalog, &BoundFiles, text, &others)?
        {
            return Ok(resolved);
        }
        let key = marfa_rules::names::folded(text.trim());
        let resolved = match unresolved.known.get(&key) {
            Some(why) => Resolved::Unanswered(why.clone()),
            None => resolver.resolve(text)?,
        };
        if let Resolved::Unanswered(why) = &resolved {
            unresolved.refused.insert(key, why.clone());
        }
        Ok(resolved)
    }
}

pub(super) fn text_held(conn: &Connection, bound: &state::Bound) -> Result<bool> {
    Ok(held_text(conn, bound)?.is_some())
}

pub(super) enum Held {
    Text,
    // The item whose link was taken out.
    Unlinked(String),
}

// folder-documents/edges-flag-own-line
pub(super) fn held_text(conn: &Connection, bound: &state::Bound) -> Result<Option<Held>> {
    let Some(held) = &bound.held else {
        return Ok(None);
    };
    let (true, Some(shown)) = (held.links(), &bound.presentation) else {
        return Ok(Some(Held::Text));
    };
    // The folder wrote these bytes, whatever has become of a name in them since.
    if bound.written_hash.as_ref() == Some(&bound.content_hash) {
        return Ok(None);
    }
    let catalog = crate::catalog::load(conn)?;
    let held = held.to_string();
    let mut lines = shown.front().keys();
    if bound.writes.edges_due() || lines.any(|name| stood_down(&held, name)) {
        return Ok(Some(Held::Text));
    }
    // An item in the bin too, whose file goes with it.
    let host = crate::store::items_by_ids(conn, std::slice::from_ref(&bound.item_id))?.pop();
    let Some(host) = host else {
        return Ok(None);
    };
    let embeds = embeds::shown_in(conn, &host, &bound.path, shown.body(), &catalog)?;
    for id in references_of(conn, &host.id)? {
        let mut stands = !(bound.links.contains(&id) || bound.embeds.contains(&id))
            || embeds.iter().any(|embed| embed.item.as_ref() == Some(&id))
            || bound.lines.iter().any(|line| {
                line.edge_type == LINK_EDGE && line.end == End::From && line.other == id
            });
        for raw in text::links(shown.body()) {
            stands = stands || names(conn, &catalog, &host.id, &raw, &id)?;
        }
        if !stands {
            return Ok(Some(Held::Unlinked(id)));
        }
    }
    Ok(None)
}

fn references_of(conn: &Connection, item_id: &str) -> Result<Vec<String>> {
    Ok(crate::store::edges_from(conn, item_id)?
        .into_iter()
        .filter(|edge| edge.edge_type == LINK_EDGE)
        .map(|edge| edge.to_id)
        .collect())
}

fn names(conn: &Connection, catalog: &Catalog, host: &str, raw: &str, id: &str) -> Result<bool> {
    let name = Typed::new(raw).name;
    Ok(
        recorded(conn, host, "link", raw, &[id.to_string()])?.is_some()
            || resolve::answers_to(conn, catalog, &BoundFiles, &name, id)?,
    )
}

// folder-documents/edges-flag-new-text
pub(super) fn links_waiting(
    conn: &Connection,
    bound: Option<&state::Bound>,
    (item, catalog): (&Item, &Catalog),
) -> Result<Option<super::Hold>> {
    if !bound.is_some_and(|bound| bound.held.as_ref().is_some_and(super::Hold::links)) {
        return Ok(None);
    }
    let mut standing = references_of(conn, &item.id)?;
    standing.push(item.id.clone());
    let body = item
        .properties
        .get(fields::body_field(catalog, &item.r#type));
    let mut reasons = Vec::new();
    for raw in text::links(body.and_then(Value::as_str).unwrap_or_default()) {
        let mut made = false;
        for id in &standing {
            made = made || names(conn, catalog, &item.id, &raw, id)?;
        }
        if !made {
            reasons.push(format!("[[{raw}]] in its body {LOOKED_UP}"));
        }
    }
    Ok((!reasons.is_empty()).then(|| super::Hold::EdgesWaiting(reasons.join("; "))))
}

/// Rendering is also used to detect unsaved edits, so it must resolve
/// names from the copy alone, without a network-dependent answer.
pub(super) fn body_links(
    conn: &Connection,
    item: &Item,
    body: &str,
    catalog: &Catalog,
    names: &Names,
) -> Result<Vec<String>> {
    crate::store::refuse_unless_usable(conn)?;
    let references = references_of(conn, &item.id)?;
    let mut found = Vec::new();
    for raw in text::links(body) {
        if let Some(id) = recorded(conn, &item.id, "link", &raw, &references)? {
            if id != item.id && !found.contains(&id) {
                found.push(id);
            }
            continue;
        }
        let resolved = resolve_reference(&Typed::new(&raw), |text| -> Result<Resolved> {
            if let Some(resolved) =
                resolve::existing(conn, catalog, &BoundFiles, text, &references)?
            {
                return Ok(resolved);
            }
            if is_id(text) {
                return Ok(match held_item(conn, text)? {
                    Some(item) => Resolved::Found {
                        id: item.id,
                        r#type: Some(item.r#type),
                    },
                    None => Resolved::Unmatched,
                });
            }
            Ok(match names.of(text) {
                Some(ids) if ids.len() == 1 => Resolved::Found {
                    id: ids.iter().next().expect("one").clone(),
                    r#type: None,
                },
                Some(_) => Resolved::Ambiguous,
                None => Resolved::Unmatched,
            })
        })?;
        if let Resolved::Found { id, .. } = resolved
            && id != item.id
            && !found.contains(&id)
        {
            found.push(id);
        }
    }
    Ok(found)
}

// The mark first: a row missing under a mark already read as complete is truly not held.
pub(super) fn held_item(conn: &Connection, id: &str) -> Result<Option<Item>> {
    let completeness = crate::store::read_completeness(conn)?;
    crate::store::held_or_refused(crate::store::item_by_id(conn, id)?, completeness)
}

fn recorded(
    conn: &Connection,
    item_id: &str,
    kind: &str,
    raw: &str,
    standing: &[String],
) -> Result<Option<String>> {
    let other: Option<String> = conn
        .query_row(
            "SELECT other_id FROM body_names
              WHERE item_id = ?1 AND kind = ?2 AND text = ?3 AND state = 'resolved'",
            [item_id, kind, raw],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let Some(other) = other.filter(|other| standing.contains(other)) else {
        return Ok(None);
    };
    Ok(crate::store::item_by_id(conn, &other)?
        .filter(|held| {
            matches!(
                held.state,
                crate::model::ItemState::Active | crate::model::ItemState::Archived
            )
        })
        .map(|held| held.id))
}

#[cfg(test)]
mod tests {
    use super::{Unmade, Unsent};

    #[test]
    fn a_flag_names_every_change_and_gives_the_way_out_that_works() {
        let one = [Unmade::Remove("the “about” link to “Shelf”".into())];
        let three = [
            Unmade::Add("the tag “t2”".into()),
            Unmade::state(crate::model::ItemState::Archived),
            Unmade::Remove("the “about” link to “Shelf”".into()),
        ];
        assert_eq!(Unsent::Changed.flag(&[]), None);
        assert_eq!(
            Unsent::Changed.flag(&one).unwrap(),
            "Marfa didn't remove the “about” link to “Shelf”, because it can't tell this file apart from an older copy of it. Make the change in Marfa, or edit the file's text, save, and make it again once the file updates."
        );
        assert_eq!(
            Unsent::Behind.flag(&three).unwrap(),
            "Marfa didn't add the tag “t2”, change the state to archived, or remove the “about” link to “Shelf”, because this file is older than the item in Marfa. Make the changes in Marfa."
        );
        assert_eq!(
            Unsent::Original.flag(&one[..]).unwrap(),
            "Marfa didn't remove the “about” link to “Shelf”, because this file became a conflicted copy and still names the original item. Make the change in Marfa."
        );
        assert_eq!(Unsent::of(Some(2), Some(2)), Unsent::Unrecorded);
        assert_eq!(Unsent::of(Some(1), Some(2)), Unsent::Behind);
        assert_eq!(Unsent::of(Some(3), Some(2)), Unsent::Unknown);
        assert_eq!(Unsent::of(None, Some(2)), Unsent::Unknown);
        assert_eq!(Unsent::of(Some(2), None), Unsent::Unknown);
    }
}
