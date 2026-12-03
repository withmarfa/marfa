//! Which item a body's link or embed names, among the items the reader is given.

use std::collections::BTreeSet;
use std::path::Path;

use crate::body::{Embed, Typed, is_id};
use crate::mime;
use crate::names::{folded, name_of, same, title_of};

pub const FILE_TYPE: &str = "core.file";

#[derive(Debug, Clone)]
pub enum Resolved {
    Found { id: String, r#type: Option<String> },
    Unmatched,
    Ambiguous,
    Waiting,
    Unanswered(String),
}

/// Every name a link may give the file placed at `path`, folded: the path and the file's name, each with and without the extension.
pub fn file_names(path: &str) -> Vec<String> {
    let stem = |text: &str| match text.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() && !stem.ends_with('/') => stem.to_string(),
        _ => text.to_string(),
    };
    let mut names = vec![
        path.to_string(),
        stem(path),
        name_of(path).to_string(),
        title_of(path),
    ];
    names.iter_mut().for_each(|name| *name = folded(name));
    names.sort();
    names.dedup();
    names
}

/// Keep both spellings until resolution: C# notes may be a whole title,
/// and reading it as a heading on C must not quietly choose another item.
pub fn resolve_reference<E>(
    typed: &Typed,
    mut resolve: impl FnMut(&str) -> Result<Resolved, E>,
) -> Result<Resolved, E> {
    if typed.name.is_empty() {
        return Ok(Resolved::Unmatched);
    }
    let found = resolve(&typed.name)?;
    // An id is read as an id alone (`folder-documents/edge-id-read`), so what follows it
    // cannot make it name another item.
    if let Resolved::Found { id, .. } = &found
        && typed.raw != typed.name
        && !is_id(&typed.name)
    {
        match resolve(&typed.raw)? {
            Resolved::Found { id: whole, .. } if whole != *id => return Ok(Resolved::Ambiguous),
            Resolved::Ambiguous => return Ok(Resolved::Ambiguous),
            Resolved::Waiting => return Ok(Resolved::Waiting),
            Resolved::Unanswered(why) => return Ok(Resolved::Unanswered(why)),
            _ => {}
        }
    }
    Ok(found)
}

/// The items an item already references, which a link in its body names before any other.
/// An item in the bin is never added, so it answers to nothing, by id included.
#[derive(Debug, Default)]
pub struct Referenced {
    named: Vec<(String, BTreeSet<String>)>,
}

impl Referenced {
    pub fn add(&mut self, id: &str, title: Option<&str>, paths: &[String]) {
        if self.named.iter().any(|(held, _)| held == id) {
            return;
        }
        let mut names: BTreeSet<String> = title
            .map(|title| folded(title.trim()))
            .into_iter()
            .collect();
        for path in paths {
            names.extend(file_names(path));
        }
        self.named.push((id.to_string(), names));
    }

    /// `None` where none of them answers to `text`.
    pub fn named(&self, text: &str) -> Option<Resolved> {
        let text = text.trim();
        let wanted = folded(text);
        let by_id = is_id(text);
        let mut found = self
            .named
            .iter()
            .filter(|(id, names)| text == id || !by_id && names.contains(&wanted))
            .map(|(id, _)| id);
        let first = found.next()?;
        Some(match found.next() {
            Some(_) => Resolved::Ambiguous,
            None => Resolved::Found {
                id: first.clone(),
                r#type: None,
            },
        })
    }

    /// What they alone say a link names, `None` where its name answers to none of them.
    pub fn among(&self, typed: &Typed) -> Option<Resolved> {
        let named = self.named(&typed.name)?;
        if let Resolved::Found { id, .. } = &named
            && typed.raw != typed.name
            && !is_id(&typed.name)
        {
            match self.named(&typed.raw) {
                Some(Resolved::Found { id: whole, .. }) if whole != *id => {
                    return Some(Resolved::Ambiguous);
                }
                Some(Resolved::Ambiguous) => return Some(Resolved::Ambiguous),
                _ => {}
            }
        }
        Some(named)
    }
}

pub fn carries_frontmatter(path: &Path) -> bool {
    matches!(extension_of(path).as_deref(), Some("md" | "markdown"))
}

pub fn is_document(path: &Path) -> bool {
    carries_frontmatter(path) || extension_of(path).as_deref() == Some("txt")
}

fn extension_of(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_lowercase)
}

/// A path's directory with its trailing `/`, empty at the root.
pub fn dir_of(path: &str) -> &str {
    path.rfind('/').map_or("", |at| &path[..=at])
}

/// `path` read from the file at `host`, a leading `/` from the folder's root
/// as Obsidian reads the vault's; `None` where it leads out of the folder.
pub fn joined(host: &str, path: &str) -> Option<String> {
    let (from, path) = match path.strip_prefix('/') {
        Some(rooted) => ("", rooted),
        None => (dir_of(host), path),
    };
    let mut parts: Vec<&str> = from.split('/').filter(|part| !part.is_empty()).collect();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            name => parts.push(name),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

pub fn is_note(name: &str) -> bool {
    is_document(Path::new(name_of(name)))
}

/// Whether a name, with no file answering to it, is still plainly a file's:
/// its extension names a MIME type. `![[Dr. Smith]]` is a note to Obsidian.
pub fn file_like(name: &str) -> bool {
    !is_note(name) && mime::of_extension(Path::new(name)).is_some()
}

/// The name an embed gives its file, and whether a file's name alone may answer it; `None` where it names no file.
pub fn read_as(embed: &Embed) -> Option<(&str, bool)> {
    match embed {
        Embed::Named { name, .. } if !(name.starts_with("./") || name.starts_with("../")) => {
            Some((name, true))
        }
        Embed::Named { name: path, .. } | Embed::Path { path, .. } => Some((path, false)),
        Embed::Spaced { .. } => None,
    }
}

/// A file an embed may name.
pub struct Candidate {
    pub id: String,
    pub paths: Vec<String>,
    /// Its file names and title, folded.
    pub names: Vec<String>,
}

impl Candidate {
    pub fn new(id: &str, title: Option<&str>, paths: Vec<String>) -> Candidate {
        let mut names: Vec<String> = paths.iter().map(|path| folded(name_of(path))).collect();
        names.extend(title.map(|title| folded(title.trim())));
        Candidate {
            id: id.to_string(),
            paths,
            names,
        }
    }
}

pub enum Pick {
    One(String),
    Many,
    None,
}

/// The one of `candidates` that `name` names in a body placed at `host_paths`.
pub fn pick(candidates: &[Candidate], host_paths: &[String], name: &str, by_name: bool) -> Pick {
    let one = |found: Vec<&Candidate>| match found.as_slice() {
        [] => Pick::None,
        [one] => Pick::One(one.id.clone()),
        _ => Pick::Many,
    };
    if !by_name {
        for host in host_paths {
            if let Some(at) = joined(host, name) {
                let placed: Vec<&Candidate> = candidates
                    .iter()
                    .filter(|held| held.paths.iter().any(|path| same(path, &at)))
                    .collect();
                if !placed.is_empty() {
                    return one(placed);
                }
            }
        }
    }
    let wanted = folded(name_of(name.trim()));
    one(candidates
        .iter()
        .filter(|held| held.names.contains(&wanted))
        .collect())
}

/// The file the host's own edges say an embed names
/// (`device/embed-attached-first`): one attached to the host, and only where
/// none answers, one the host references, so an attach's embed names the
/// file it attached whatever else shares its name.
pub fn held(
    attached: &[Candidate],
    referenced: &[Candidate],
    host_paths: &[String],
    name: &str,
    by_name: bool,
) -> Pick {
    match pick(attached, host_paths, name, by_name) {
        Pick::None => pick(referenced, host_paths, name, by_name),
        picked => picked,
    }
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;

    use super::*;

    fn found(id: &str) -> Resolved {
        Resolved::Found {
            id: id.into(),
            r#type: None,
        }
    }

    fn resolved(typed: &Typed, mut resolve: impl FnMut(&str) -> Resolved) -> Resolved {
        match resolve_reference(typed, |text| Ok::<_, Infallible>(resolve(text))) {
            Ok(resolved) => resolved,
            Err(never) => match never {},
        }
    }

    #[test]
    fn a_body_reference_never_guesses_when_the_whole_name_is_unsettled() {
        let typed = Typed::new("Note#part|shown");
        for whole in [
            Resolved::Ambiguous,
            Resolved::Waiting,
            Resolved::Unanswered("permission_denied".into()),
            found("other"),
        ] {
            let actual = resolved(&typed, |text| {
                if text == "Note" {
                    found("note")
                } else {
                    whole.clone()
                }
            });
            assert!(!matches!(actual, Resolved::Found { .. }));
            if matches!(whole, Resolved::Waiting) {
                assert!(matches!(actual, Resolved::Waiting));
            }
        }
    }

    #[test]
    fn an_id_names_its_item_whatever_alias_follows_it() {
        let id = "01a10ed5-92a0-73e0-96d2-32cc12d86082";
        let actual = resolved(&Typed::new(&format!("{id}|Shown")), |text| {
            if text == id {
                found(id)
            } else {
                Resolved::Waiting
            }
        });
        assert!(matches!(actual, Resolved::Found { id: named, .. } if named == id));
    }

    #[test]
    fn a_body_reference_keeps_the_target_when_its_suffix_is_unambiguous() {
        for whole in [Resolved::Unmatched, found("note")] {
            let actual = resolved(&Typed::new("Note#part"), |text| {
                if text == "Note" {
                    found("note")
                } else {
                    whole.clone()
                }
            });
            assert!(matches!(actual, Resolved::Found { id, .. } if id == "note"));
        }
    }

    #[test]
    fn a_placed_file_answers_to_its_path_and_name_with_and_without_the_extension() {
        assert_eq!(
            file_names("Work/Plan.MD"),
            ["plan", "plan.md", "work/plan", "work/plan.md"]
        );
        assert_eq!(file_names(".hidden"), [".hidden"]);
        assert_eq!(file_names("dir.d/.env"), [".env", "dir.d/.env"]);
    }

    #[test]
    fn a_path_reads_from_where_the_host_is_placed_and_else_by_its_name() {
        let held = |id: &str, path: &str| Candidate::new(id, Some("pic.png"), vec![path.into()]);
        let files = [held("a", "notes/img/pic.png"), held("b", "other/pic.png")];
        let host = ["notes/day.md".to_string()];
        assert!(matches!(pick(&files, &host, "img/pic.png", false), Pick::One(id) if id == "a"));
        assert!(
            matches!(pick(&files, &host, "../other/pic.png", false), Pick::One(id) if id == "b")
        );
        assert!(matches!(
            pick(&files, &[], "img/pic.png", false),
            Pick::Many
        ));
        assert!(matches!(pick(&files, &host, "PIC.png", true), Pick::Many));
        assert!(matches!(pick(&files[..1], &[], "Pic.PNG", true), Pick::One(id) if id == "a"));
        assert!(matches!(pick(&files, &host, "none.png", true), Pick::None));
    }

    #[test]
    fn referenced_items_answer_by_title_path_and_id() {
        let mut referenced = Referenced::default();
        referenced.add("one", Some(" Plan "), &["Work/Roadmap.md".into()]);
        referenced.add("two", Some("Other#part"), &[]);
        for name in ["plan", "PLAN", "work/roadmap", "Roadmap.md", "one"] {
            assert!(
                matches!(referenced.named(name), Some(Resolved::Found { id, .. }) if id == "one"),
                "{name}"
            );
        }
        assert!(referenced.named("Missing").is_none());
        // The whole text names another of them, so the link is neither's.
        referenced.add("three", Some("Other"), &[]);
        assert!(matches!(
            referenced.among(&Typed::new("Other#part")),
            Some(Resolved::Ambiguous)
        ));
        referenced.add("four", Some("plan"), &[]);
        assert!(matches!(
            referenced.named("Plan"),
            Some(Resolved::Ambiguous)
        ));
    }
}
