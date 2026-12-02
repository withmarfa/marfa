//! How an embed's path or name is read, as Obsidian reads one.

use std::path::Path;

use serde_json::Value;

use crate::model::Item;
use marfa_rules::body::Embed;
use marfa_rules::catalog::Catalog;
use marfa_rules::names::{folded, name_of, same};

pub(crate) const FILE_TYPE: &str = "core.file";

/// The hash of a file item's bytes; `None` for an item that is not one.
pub(crate) fn bytes_of<'a>(item: &'a Item, catalog: &Catalog) -> Option<&'a str> {
    blob_ref_of(catalog, &item.r#type, &item.properties)
}

/// `bytes_of`, for a row's type and properties.
pub(crate) fn blob_ref_of<'a>(
    catalog: &Catalog,
    r#type: &str,
    properties: &'a serde_json::Map<String, Value>,
) -> Option<&'a str> {
    if !catalog.matches(FILE_TYPE, r#type) {
        return None;
    }
    properties.get("blob_ref").and_then(Value::as_str)
}

fn extension_of(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_lowercase)
}

pub(crate) fn carries_frontmatter(path: &Path) -> bool {
    matches!(extension_of(path).as_deref(), Some("md" | "markdown"))
}

pub(crate) fn is_document(path: &Path) -> bool {
    carries_frontmatter(path) || extension_of(path).as_deref() == Some("txt")
}

/// The directory a path sits in, with its trailing `/`.
pub(crate) fn dir_of(path: &str) -> &str {
    path.rfind('/').map_or("", |at| &path[..=at])
}

/// `path` read from the file at `host`, a leading `/` from the folder's root
/// as Obsidian reads the vault's; `None` where it leads out of the folder.
pub(crate) fn joined(host: &str, path: &str) -> Option<String> {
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

/// Whether a name is a document's, which an embed shows as a note.
pub(crate) fn is_note(name: &str) -> bool {
    is_document(Path::new(name_of(name)))
}

/// Whether a name, with no file answering to it, is still plainly a file's:
/// its extension names a MIME type. `![[Dr. Smith]]` is a note to Obsidian.
pub(crate) fn file_like(name: &str) -> bool {
    !is_note(name)
        && crate::blob::mime_type_for(Path::new(name), None) != "application/octet-stream"
}

/// Whether `path` answers to `name`: the whole path, or its ending at a
/// directory's edge, as a folder compares names.
pub(crate) fn answers(path: &str, name: &str) -> bool {
    let (path, name) = (folded(path), folded(name.trim_start_matches('/')));
    path == name || path.ends_with(&format!("/{name}"))
}

/// The file `![[name]]` names among `files`: the root path, else the nearest,
/// then the shallowest, then path order, so every machine resolves it alike.
pub(crate) fn named<'f>(
    host: &str,
    name: &str,
    files: impl IntoIterator<Item = &'f str>,
) -> Option<String> {
    files
        .into_iter()
        .filter(|file| answers(file, name))
        .min_by_key(|file| {
            let exact = same(file, name.trim_start_matches('/'));
            let beside = same(dir_of(file), dir_of(host));
            (!exact, !beside, file.matches('/').count(), file.to_string())
        })
        .map(str::to_string)
}

/// An embed's name and whether it is read as Obsidian reads a name; `![[./x]]`
/// and `![[../x]]` are paths. `None` for a raw-space path.
pub(crate) fn read_as(embed: &Embed) -> Option<(&str, bool)> {
    match embed {
        Embed::Named { name, .. } if !(name.starts_with("./") || name.starts_with("../")) => {
            Some((name, true))
        }
        Embed::Named { name: path, .. } | Embed::Path { path, .. } => Some((path, false)),
        Embed::Spaced { .. } => None,
    }
}

/// A file item and the names an embed may call it by, folded: its title,
/// and the file name of each path it sits at.
pub(crate) struct Candidate {
    pub id: String,
    pub paths: Vec<String>,
    pub names: Vec<String>,
}

pub(crate) enum Pick {
    One(String),
    Many,
    None,
}

/// The candidate an embed names: by a path, the one placed where the path
/// leads from where the host is placed; else, as by a name, the one whose
/// title or file name is the embed's file name, as a folder's pull reads it.
pub(crate) fn pick(
    candidates: &[Candidate],
    host_paths: &[String],
    name: &str,
    by_name: bool,
) -> Pick {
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
pub(crate) fn held(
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
