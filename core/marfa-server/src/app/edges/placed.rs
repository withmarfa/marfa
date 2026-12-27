use std::collections::BTreeMap;

use rusqlite::Transaction;
use serde_json::Value;

use super::read::from_reach;
use super::{rows, write};
use crate::app::access::Caller;
use crate::app::answers::ANSWER_BYTES;
use crate::app::catalog::Catalog;
use crate::app::refusal::Result;

const MOST_CHARACTERS: usize = 1024;

#[derive(Default)]
pub struct Counts {
    pub direct: i64,
    pub deeper: i64,
}

#[derive(Default)]
pub struct Level {
    pub direct_files: i64,
    pub total_files: i64,
    pub unreadable: i64,
    pub directories: BTreeMap<String, Counts>,
    // The first directory left out, once those kept come to what a part of an answer holds.
    pub next: Option<String>,
}

fn names(path: &str) -> impl Iterator<Item = &str> {
    path.split('/')
        .filter(|name| !name.is_empty() && *name != ".")
}

pub fn under_names(text: &str) -> Option<Vec<String>> {
    if text.chars().count() > MOST_CHARACTERS
        || marfa_rules::edges::depth_below_root(text).is_none()
    {
        return None;
    }
    Some(names(text).map(str::to_string).collect())
}

enum Place<'a> {
    Elsewhere,
    Here,
    In { name: &'a str, deeper: bool },
}

fn place<'a>(path: &'a str, under: &[String]) -> Place<'a> {
    let mut names = names(path);
    if under.iter().any(|held| names.next() != Some(held)) {
        return Place::Elsewhere;
    }
    match (names.next(), names.next()) {
        (None, _) => Place::Elsewhere,
        (Some(_), None) => Place::Here,
        (Some(name), Some(_)) => Place::In {
            name,
            deeper: names.next().is_some(),
        },
    }
}

impl Level {
    // What is left out sorts after all that is kept, so a name that is kept was counted from its
    // first file on.
    fn count(&mut self, name: &str, deeper: bool, held: &mut usize) {
        if self.next.as_deref().is_some_and(|next| name >= next) {
            return;
        }
        if !self.directories.contains_key(name) {
            *held += printed(name);
            self.directories.insert(name.to_string(), Counts::default());
        }
        if let Some(counts) = self.directories.get_mut(name) {
            counts.direct += i64::from(!deeper);
            counts.deeper += i64::from(deeper);
        }
        while *held > ANSWER_BYTES && self.directories.len() > 1 {
            let last = self.directories.pop_last().map(|(name, _)| name);
            *held -= last.as_deref().map_or(0, printed);
            self.next = last;
        }
    }
}

fn printed(name: &str) -> usize {
    Value::from(name).to_string().len()
}

pub fn directories(
    (tx, caller, catalog): (&Transaction<'_>, &Caller, &Catalog),
    folder_id: &str,
    under: &[String],
    from: Option<&str>,
) -> Result<Level> {
    let reach = from_reach(tx, caller, catalog)?;
    let mut level = Level::default();
    let mut held = 0;
    rows::placements(tx, folder_id, reach.as_ref(), |path| {
        let Some(path) = path.filter(|path| write::folder_path_accepted(path)) else {
            level.unreadable += 1;
            return;
        };
        level.total_files += 1;
        match place(path, under) {
            Place::Elsewhere => {}
            Place::Here => level.direct_files += 1,
            Place::In { name, .. } if from.is_some_and(|from| name < from) => {}
            Place::In { name, deeper } => level.count(name, deeper, &mut held),
        }
    })?;
    Ok(level)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn level(paths: &[String], from: Option<&str>) -> Level {
        let (mut level, mut held) = (Level::default(), 0);
        for path in paths {
            if let Place::In { name, deeper } = place(path, &[])
                && from.is_none_or(|from| name >= from)
            {
                level.count(name, deeper, &mut held);
            }
        }
        level
    }

    #[test]
    fn a_path_is_placed_by_its_names_whatever_stands_between_them() {
        let placed = |path: &str, under: &[&str]| {
            let under: Vec<String> = under.iter().map(ToString::to_string).collect();
            match place(path, &under) {
                Place::Elsewhere => "elsewhere".to_string(),
                Place::Here => "here".to_string(),
                Place::In { name, deeper } => format!("{name} {deeper}"),
            }
        };
        for (path, under, expected) in [
            ("a.md", &[][..], "here"),
            ("a/b.md", &[], "a false"),
            ("./a//b/./c.md", &[], "a true"),
            ("a/b/c.md", &["a"], "b false"),
            ("a/b.md", &["a"], "here"),
            ("a", &["a"], "elsewhere"),
            ("ab/c.md", &["a"], "elsewhere"),
            ("d/", &[], "here"),
        ] {
            assert_eq!(placed(path, under), expected, "{path} under {under:?}");
        }
    }

    #[test]
    fn parts_that_follow_one_another_hold_each_directory_once_with_all_its_files() {
        let long = "n".repeat(ANSWER_BYTES / 4);
        let name = |at: usize| format!("{at}{long}");
        let mut paths: Vec<String> = (0..10).map(|at| format!("{}/a.md", name(at))).collect();
        paths.extend((0..10).rev().map(|at| format!("{}/b/c.md", name(at))));
        let (mut seen, mut from) = (Vec::new(), None);
        loop {
            let part = level(&paths, from.as_deref());
            let bytes: usize = part.directories.keys().map(|name| printed(name)).sum();
            assert!(bytes <= ANSWER_BYTES);
            for (name, counts) in part.directories {
                assert_eq!((counts.direct, counts.deeper), (1, 1));
                seen.push(name);
            }
            from = part.next;
            if from.is_none() {
                break;
            }
        }
        assert_eq!(seen, (0..10).map(name).collect::<Vec<_>>());

        let huge = [format!("{}/a.md", "n".repeat(2 * ANSWER_BYTES))];
        assert_eq!(level(&huge, None).directories.len(), 1);
    }
}
