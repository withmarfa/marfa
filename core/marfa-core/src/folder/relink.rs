//! folder-documents/body-link-retitled

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use rusqlite::Connection;
use serde_json::{Map, Value};

use super::PullReport;
use super::document::Presentation;
use super::lines::BoundFiles;
use super::names::title_stem;
use super::pull::Basis;
use super::{Folder, LINK_EDGE, bytes_of, fields, lines, state};
use crate::body::resolve::{self, Names};
use crate::body::rule;
use crate::error::CoreError;
use crate::model::{Edit, ItemState, Subject, Verdict};
use crate::{Based, Body, Result, store};
use marfa_rules::body::{self as text, Typed, is_id};
use marfa_rules::catalog::Catalog;
use marfa_rules::names::folded;

const QUEUED: &str = "folder_relink/";
const REFUSED: &str = "folder_relink_refused/";

#[derive(Debug, Clone, PartialEq, Eq)]
struct Rename {
    id: String,
    title: Option<String>,
}

type Read = (String, Option<String>, Option<String>);

impl Folder {
    pub(super) fn relink(&self, report: &mut PullReport) -> Result<bool> {
        let mut changed = self.settle_relinks(report)?;
        let (links, catalog) = {
            let conn = self.core.conn()?;
            forget_refusals_of_gone(&conn)?;
            let links = linking_hosts(&conn)?;
            if links.is_empty() {
                return Ok(changed);
            }
            (links, crate::catalog::load(&conn)?)
        };
        let mut names = None;
        for (host, links) in links {
            let queued = contain(
                self.relink_document(&host, &links, &catalog, &mut names),
                report,
            )?;
            if queued == Some(true) {
                report.relinked += 1;
                changed = true;
            }
        }
        Ok(changed)
    }

    fn relink_document(
        &self,
        host: &str,
        links: &[(String, String)],
        catalog: &Catalog,
        names: &mut Option<Names>,
    ) -> Result<bool> {
        let Some(edit) = self.relinked_body(host, links, catalog, names)? else {
            return Ok(false);
        };
        match self
            .core
            .write_update(host, &edit, Based::Exact, Body::Folder)
        {
            Ok(write) => {
                store::meta_set(&*self.core.conn()?, &format!("{QUEUED}{}", write.id), host)?;
                Ok(true)
            }
            Err(
                CoreError::Invalid(_)
                | CoreError::Validation { .. }
                | CoreError::NotFound { .. }
                | CoreError::UnknownType { .. },
            ) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// folder-documents/body-link-retitled-reparsed
    fn relinked_body(
        &self,
        host: &str,
        links: &[(String, String)],
        catalog: &Catalog,
        names: &mut Option<Names>,
    ) -> Result<Option<Edit>> {
        let conn = self.core.conn()?;
        let mut stale = Vec::new();
        for (text, id) in links {
            if resolve::answers_to(&conn, catalog, &BoundFiles, &Typed::new(text).name, id)?
                || row_waits(&conn, id)?
            {
                continue;
            }
            stale.push((text, id));
        }
        if stale.is_empty() {
            return Ok(None);
        }
        #[cfg(debug_assertions)]
        if crate::fault::fails(|| format!("folder-relink/{host}")) {
            return Err(CoreError::Decoding(format!(
                "the fault folder-relink/{host} was set"
            )));
        }
        let Some(bound) = state::bound_to_item(&conn, host)? else {
            return Ok(None);
        };
        if lines::text_held(&conn, &bound)?
            || !bound.writes.queued.is_empty()
            || !bound.writes.refused.is_empty()
            || bound.writes.landing.is_some()
            || bound.writes.misread
        {
            return Ok(None);
        }
        let Some(item) = store::item_by_id(&conn, host)? else {
            return Ok(None);
        };
        if bytes_of(&item, catalog).is_some()
            || !matches!(item.state, ItemState::Active | ItemState::Archived)
            || row_waits(&conn, host)?
        {
            return Ok(None);
        }
        let refused_at = store::meta_get(&conn, &format!("{REFUSED}{host}"))?;
        if refused_at.is_some_and(|version| version == item.version.to_string()) {
            return Ok(None);
        }
        match self.read(self.root.join(&bound.path)) {
            Ok(bytes) if state::hash(&bytes) == bound.content_hash => {}
            _ => return Ok(None),
        }
        let names = match names {
            Some(names) => names,
            None => names.insert(Names::load(&conn, catalog, &BoundFiles)?),
        };
        let mut renamed: HashMap<String, Rename> = HashMap::new();
        for (text, id) in stale {
            let Some(target) = store::item_by_id(&conn, id)? else {
                continue;
            };
            let title = target
                .properties
                .get(fields::title_field(catalog, &target.r#type))
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default();
            renamed.insert(text.trim().to_string(), renamed_to(title, id, names));
        }
        if renamed.is_empty() {
            return Ok(None);
        }
        let field = fields::body_field(catalog, &item.r#type);
        let body = rule::body_of(catalog, &item);
        let Some(new) = relinked(body, &renamed) else {
            return Ok(None);
        };
        if new == body {
            return Ok(None);
        }
        let mut properties = Map::new();
        properties.insert(field.to_string(), Value::String(new));
        Ok(Some(Edit {
            properties,
            base_version: Some(item.version),
            ..Edit::default()
        }))
    }

    /// folder-documents/body-link-retitled-behind, folder-documents/body-link-retitled-withdrawn
    fn settle_relinks(&self, report: &mut PullReport) -> Result<bool> {
        let queued = store::meta_under(&*self.core.conn()?, QUEUED)?;
        let mut changed = false;
        for (id, host) in queued {
            changed |= contain(self.settle_relink(&id, &host), report)?.unwrap_or(false);
        }
        Ok(changed)
    }

    fn settle_relink(&self, id: &str, host: &str) -> Result<bool> {
        let refused = format!("{REFUSED}{host}");
        let row = store::queued_write(&*self.core.conn()?, id)?;
        let (settled, changed) = match row {
            None => (true, false),
            Some(row) => match row.verdict {
                Some(Verdict::Accepted | Verdict::Merged | Verdict::Conflicted) => {
                    store::meta_delete(&*self.core.conn()?, &refused)?;
                    (true, false)
                }
                Some(Verdict::Refused) => {
                    if let Some(version) = row.base_version {
                        store::meta_set(&*self.core.conn()?, &refused, &version.to_string())?;
                    }
                    let discarded = self.core.discard(id)?;
                    (discarded, discarded)
                }
                Some(Verdict::Blocked) if row.withdrawable() => {
                    match self.core.withdraw_alone(id) {
                        Ok(withdrawn) => (withdrawn, withdrawn),
                        Err(error) if error.is_environmental() => (false, false),
                        Err(error) => return Err(error),
                    }
                }
                _ => (false, false),
            },
        };
        if settled {
            store::meta_delete(&*self.core.conn()?, &format!("{QUEUED}{id}"))?;
        }
        Ok(changed)
    }

    /// folder-files/delete-unshown-change
    pub(super) fn renames_set_aside(
        &self,
        mut agreed: Presentation,
        presented: &Presentation,
        bound: &state::Bound,
        (links, lines): (&[String], &[state::Line]),
        basis: Basis<'_>,
    ) -> Result<Presentation> {
        if agreed.body() != presented.body()
            && let Some(pairs) = names_alone(agreed.body(), presented.body())
            && self.still_mean(&pairs, agreed.body(), &bound.links, basis)?
        {
            agreed = agreed.with_body(presented.body());
        }
        for (field, value) in presented.front() {
            let Some((def, end)) = basis.1.named(field) else {
                continue;
            };
            // A body link whose name answers to nothing yet is rendered as a line of its edge.
            let items = |links: &[String], lines: &[state::Line]| -> HashSet<String> {
                let of_field = |line: &&state::Line| line.edge_type == def.id && line.end == end;
                let linked = links.iter().filter(|_| field == LINK_EDGE);
                let lines = lines.iter().filter(of_field).map(|line| &line.other);
                lines.chain(linked).cloned().collect()
            };
            if items(&bound.links, &bound.lines) == items(links, lines) {
                agreed = agreed.with(field, Some(value.clone()));
            }
        }
        Ok(agreed)
    }

    // Counted, since no record says which link meant which item: more names replaced than items retitled is somebody's edit.
    fn still_mean(
        &self,
        pairs: &[(String, String)],
        old: &str,
        meant: &[String],
        (catalog, _, names): Basis<'_>,
    ) -> Result<bool> {
        let written: HashSet<String> = text::link_parts(old)
            .iter()
            .map(|link| folded(link.name.text.trim()))
            .collect();
        let (mut items, mut answers) = (0, HashSet::new());
        for id in meant {
            let title = self.title_or_id(id, catalog)?;
            let called = [id.clone(), folded(&title), folded(&title_stem(&title))];
            if title != *id && called.iter().all(|name| !written.contains(name)) {
                items += 1;
                answers.extend(called);
            }
        }
        let replaced: HashSet<String> = pairs.iter().map(|(was, _)| folded(was)).collect();
        Ok(replaced.len() <= items
            && pairs.iter().all(|(_, now)| {
                let known = |ids: &BTreeSet<String>| ids.iter().all(|id| answers.contains(id));
                answers.contains(&folded(now)) || names.of(now).is_some_and(known)
            }))
    }
}

pub(super) fn unsettled(conn: &Connection) -> Result<HashSet<String>> {
    Ok(store::meta_under(conn, QUEUED)?
        .into_iter()
        .map(|(id, _)| id)
        .collect())
}

fn contain<T>(result: Result<T>, report: &mut PullReport) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(
            error @ (CoreError::StorageFull(_)
            | CoreError::Store(_)
            | CoreError::StoreBusy(_)
            | CoreError::Fault(_)),
        ) => Err(error),
        Err(error) => {
            crate::telemetry::unrelinked!(&error);
            report.unrelinked += 1;
            Ok(None)
        }
    }
}

fn row_waits(conn: &Connection, id: &str) -> Result<bool> {
    Ok(store::waiting_writes_for_item(conn, id)?
        .iter()
        .any(|write| write.kind.subject() == Some(Subject::Item)))
}

fn linking_hosts(conn: &Connection) -> Result<BTreeMap<String, Vec<(String, String)>>> {
    let mut statement = conn.prepare(
        "SELECT item_id, text, other_id FROM body_names
          WHERE kind = 'link' AND state = 'resolved'
            AND other_id IS NOT NULL AND other_id <> item_id",
    )?;
    let mut hosts: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    for row in rows {
        let (host, text, id) = row?;
        hosts.entry(host).or_default().push((text, id));
    }
    Ok(hosts)
}

fn forget_refusals_of_gone(conn: &Connection) -> Result<()> {
    conn.execute(
        "DELETE FROM meta
          WHERE key >= ?1 AND key < ?2
            AND substr(key, length(?1) + 1) NOT IN (SELECT id FROM items)",
        rusqlite::params![REFUSED, store::prefix_end(REFUSED)],
    )?;
    Ok(())
}

fn renamed_to(title: &str, id: &str, names: &Names) -> Rename {
    let usable = !title.is_empty()
        && !title.contains(['[', ']', '|', '#', '^', '\n', '\r'])
        && !is_id(title);
    let alone = || {
        let typed = Typed::new(title);
        typed.raw == typed.name
            && names
                .of(&typed.name)
                .is_some_and(|ids| ids.len() == 1 && ids.contains(id))
    };
    Rename {
        id: id.to_string(),
        title: (usable && alone()).then(|| title.to_string()),
    }
}

fn relinked(body: &str, renamed: &HashMap<String, Rename>) -> Option<String> {
    let new = rewritten(body, renamed);
    if reads_as_meant(body, &new, renamed) {
        return Some(new);
    }
    let by_id: HashMap<String, Rename> = renamed
        .iter()
        .map(|(text, rename)| {
            let id = rename.id.clone();
            (text.clone(), Rename { id, title: None })
        })
        .collect();
    let new = rewritten(body, &by_id);
    reads_as_meant(body, &new, &by_id).then_some(new)
}

fn names_alone(old: &str, new: &str) -> Option<Vec<(String, String)>> {
    let (mut renamed, mut pairs) = (HashMap::new(), Vec::new());
    for (was, now) in text::link_parts(old).into_iter().zip(text::link_parts(new)) {
        let [name, id] = [was.name, now.name].map(|part| part.text.trim().to_string());
        if name != id {
            let title = (!is_id(&id)).then(|| id.clone());
            pairs.push((name, id.clone()));
            renamed.insert(was.target, Rename { id, title });
        }
    }
    (rewritten(old, &renamed) == new).then_some(pairs)
}

fn rewritten(body: &str, renamed: &HashMap<String, Rename>) -> String {
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    for link in text::link_parts(body) {
        let Some(rename) = renamed.get(&link.target) else {
            continue;
        };
        let start = byte_at(body, link.name.start);
        let end = byte_at(body, link.name.end);
        match &rename.title {
            Some(title) => edits.push((start, end, title.clone())),
            None => {
                edits.push((start, end, rename.id.clone()));
                if link.alias.is_none() {
                    let inner = byte_at(body, link.end) - "]]".len();
                    edits.push((inner, inner, format!("|{}", link.name.text.trim())));
                }
            }
        }
    }
    let mut new = body.to_string();
    for (start, end, text) in edits.into_iter().rev() {
        new.replace_range(start..end, &text);
    }
    new
}

fn reads_as_meant(old: &str, new: &str, renamed: &HashMap<String, Rename>) -> bool {
    let meant: Vec<Read> = text::link_parts(old)
        .into_iter()
        .map(|link| {
            let heading = link.heading.map(|part| part.text);
            let alias = link.alias.map(|part| part.text);
            match renamed.get(&link.target) {
                None => (link.name.text, heading, alias),
                Some(Rename {
                    title: Some(title), ..
                }) => (title.clone(), heading, alias),
                Some(Rename { id, title: None }) => (
                    id.clone(),
                    heading,
                    alias.or_else(|| Some(link.name.text.trim().to_string())),
                ),
            }
        })
        .collect();
    let read: Vec<Read> = text::link_parts(new)
        .into_iter()
        .map(|link| {
            (
                link.name.text,
                link.heading.map(|part| part.text),
                link.alias.map(|part| part.text),
            )
        })
        .collect();
    meant == read && text::embeds(old) == text::embeds(new) && cells(old) == cells(new)
}

fn table_rows(text: &str) -> Vec<bool> {
    let lines: Vec<&str> = text
        .split('\n')
        .map(|line| line.trim_start().trim_start_matches(['>', ' ', '\t']))
        .collect();
    let delimiter = |line: &str| {
        let line = line.trim();
        line.contains('|')
            && line.contains('-')
            && line
                .chars()
                .all(|character| matches!(character, '|' | ':' | '-' | ' ' | '\t'))
    };
    let mut rows = vec![false; lines.len()];
    let mut at = 0;
    while at + 1 < lines.len() {
        if lines[at].contains('|') && delimiter(lines[at + 1]) {
            while at < lines.len() && !lines[at].trim().is_empty() {
                rows[at] = true;
                at += 1;
            }
        } else {
            at += 1;
        }
    }
    rows
}

fn cells(text: &str) -> Vec<(usize, usize)> {
    let rows = table_rows(text);
    text.split('\n')
        .enumerate()
        .filter(|(line, _)| rows[*line])
        .map(|(line, row)| {
            let mut bars = 0;
            let mut escaped = false;
            for character in row.chars() {
                match character {
                    '\\' => escaped = !escaped,
                    '|' if !escaped => bars += 1,
                    _ => escaped = false,
                }
                if character == '|' {
                    escaped = false;
                }
            }
            (line, bars)
        })
        .collect()
}

fn byte_at(text: &str, unit: u64) -> usize {
    let mut units = 0u64;
    for (at, character) in text.char_indices() {
        if units >= unit {
            return at;
        }
        units += character.len_utf16() as u64;
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0190d3b4-5c6a-7b8c-9d0e-1f2a3b4c5d6e";

    fn titled(pairs: &[(&str, &str)]) -> HashMap<String, Rename> {
        pairs
            .iter()
            .map(|(raw, title)| {
                let rename = Rename {
                    id: ID.into(),
                    title: Some(title.to_string()),
                };
                (raw.to_string(), rename)
            })
            .collect()
    }

    fn by_id(raws: &[&str]) -> HashMap<String, Rename> {
        raws.iter()
            .map(|raw| {
                let rename = Rename {
                    id: ID.into(),
                    title: None,
                };
                (raw.to_string(), rename)
            })
            .collect()
    }

    #[test]
    fn rewrites_only_the_name_of_each_link() {
        let body = "See [[Old]], [[Old|the plan]] and [[Old#Steps]].\n\n`[[Old]]` ![[Old]]\n";
        let renamed = titled(&[
            ("Old", "New"),
            ("Old|the plan", "New"),
            ("Old#Steps", "New"),
        ]);
        let new = "See [[New]], [[New|the plan]] and [[New#Steps]].\n\n`[[Old]]` ![[Old]]\n";
        assert_eq!(rewritten(body, &renamed), new);
        assert_eq!(relinked(body, &renamed).as_deref(), Some(new));
    }

    #[test]
    fn names_by_id_and_keeps_what_the_link_showed() {
        let body = "[[Old]] [[Old#^block]] [[Old|kept]]";
        let renamed = by_id(&["Old", "Old#^block", "Old|kept"]);
        let new = format!("[[{ID}|Old]] [[{ID}#^block|Old]] [[{ID}|kept]]");
        assert_eq!(rewritten(body, &renamed), new);
        assert_eq!(relinked(body, &renamed), Some(new));
    }

    #[test]
    fn counts_offsets_past_wide_characters() {
        let body = "Café 🎉 [[Ölé]] then [[Ölé|x]]";
        let renamed = titled(&[("Ölé", "Neu 🎈"), ("Ölé|x", "Neu 🎈")]);
        assert_eq!(
            rewritten(body, &renamed),
            "Café 🎉 [[Neu 🎈]] then [[Neu 🎈|x]]"
        );
    }

    #[test]
    fn a_title_that_would_hide_text_after_it_names_the_item_by_id() {
        for title in ["It`s", "Before <!-- after"] {
            let body = "See [[Old]] and `x` here, then [[Other]] <!-- c --> -->.\n";
            let renamed = titled(&[("Old", title)]);
            // The witness: renamed by title, the body reads as other links.
            let by_title = rewritten(body, &renamed);
            assert_ne!(
                text::link_parts(&by_title).len(),
                text::link_parts(body).len(),
                "{title}: {by_title}"
            );
            assert_eq!(
                relinked(body, &renamed),
                Some(body.replace("[[Old]]", &format!("[[{ID}|Old]]"))),
                "{title}"
            );
        }
    }

    #[test]
    fn a_title_that_would_join_a_link_after_it_into_code_is_never_written() {
        let body = "See [[Old]] then `[[Other]]` stays code.\n";
        let renamed = titled(&[("Old", "A`b")]);
        let new = relinked(body, &renamed).unwrap();
        assert_eq!(text::link_parts(&new).len(), 1, "{new}");
        assert_eq!(
            new,
            format!("See [[{ID}|Old]] then `[[Other]]` stays code.\n")
        );
    }

    #[test]
    fn a_link_by_id_in_a_table_row_or_quoted_table_is_left_alone() {
        let body = "| Note | Link |\n| --- | --- |\n| One | [[Old]] |\n\n[[Old]] outside\n";
        let renamed = by_id(&["Old"]);
        assert_eq!(
            rewritten(body, &renamed),
            format!(
                "| Note | Link |\n| --- | --- |\n| One | [[{ID}|Old]] |\n\n[[{ID}|Old]] outside\n"
            )
        );
        assert_eq!(relinked(body, &renamed), None);
        let quoted = "> [!note]\n> | Note | Link |\n> | --- | --- |\n> | One | [[Old]] |\n";
        assert_eq!(relinked(quoted, &renamed), None);
        // The witness: the same link outside a table is rewritten.
        let outside = "[[Old]] outside\n";
        assert_eq!(
            relinked(outside, &renamed),
            Some(format!("[[{ID}|Old]] outside\n"))
        );
    }

    #[test]
    fn a_link_by_title_in_a_table_row_keeps_its_cells() {
        let body = "| Note | Link |\n| --- | --- |\n| One | [[Old]] |\n";
        let renamed = titled(&[("Old", "New")]);
        assert_eq!(
            relinked(body, &renamed).as_deref(),
            Some("| Note | Link |\n| --- | --- |\n| One | [[New]] |\n")
        );
    }

    #[test]
    fn a_link_in_a_table_cell_keeps_its_escaped_pipe_when_it_is_renamed() {
        for (callout, prefix) in [("", ""), ("", "> "), ("> [!note]\n", "> ")] {
            let table = |one: &str, two: &str, three: &str| {
                format!(
                    "{callout}{prefix}| h | h |\n{prefix}| - | - |\n{prefix}| {one} {two} | {three} |\n"
                )
            };
            let body = table("[[Old\\|Label]]", "[[Old#Part\\|Label]]", "[[Old]]");
            let renamed = titled(&[
                ("Old|Label", "New"),
                ("Old#Part|Label", "New"),
                ("Old", "New"),
            ]);
            assert_eq!(
                relinked(&body, &renamed).as_deref(),
                Some(table("[[New\\|Label]]", "[[New#Part\\|Label]]", "[[New]]").as_str()),
                "{body}"
            );
        }
    }

    #[test]
    fn a_link_by_id_in_a_table_cell_keeps_its_escaped_pipe() {
        let body = "| h |\n| - |\n| [[Old\\|Label]] |\n";
        assert_eq!(
            relinked(body, &by_id(&["Old|Label"])),
            Some(format!("| h |\n| - |\n| [[{ID}\\|Label]] |\n"))
        );
    }

    #[test]
    fn a_rename_keeps_each_spelling_of_one_link_where_it_sits() {
        let body = "[[Old|Label]] and [[Old\\|Label]]\n\n| h |\n| - |\n| [[Old\\|Label]] |\n";
        let renamed = titled(&[("Old|Label", "New")]);
        assert_eq!(
            relinked(body, &renamed).as_deref(),
            Some("[[New|Label]] and [[Old\\|Label]]\n\n| h |\n| - |\n| [[New\\|Label]] |\n"),
            "the link outside the table names `Old\\`, so it is another link and keeps its bytes"
        );
    }

    #[test]
    fn a_link_outside_a_table_is_renamed_as_it_was_read() {
        let body = "[[Old\\|Label]] and `[[Old\\|Label]]`\n";
        let renamed = titled(&[("Old\\|Label", "New")]);
        assert_eq!(
            relinked(body, &renamed).as_deref(),
            Some("[[New|Label]] and `[[Old\\|Label]]`\n")
        );
    }

    #[test]
    fn reads_each_line_of_a_table_and_no_other() {
        let text = "intro | not\n\n| a | b |\n|:--|--:|\n| 1 | 2 |\n\nafter | x\n";
        assert_eq!(
            table_rows(text),
            [false, false, true, true, true, false, false, false]
        );
        assert_eq!(cells("| a \\| b | c |\n| --- | --- |\n"), [(0, 3), (1, 3)]);
        assert_eq!(
            table_rows("> | a | b |\n> | --- | --- |\n> | 1 | 2 |\n"),
            [true, true, true, false]
        );
    }
}
