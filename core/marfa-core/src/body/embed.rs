use serde_json::Value;

use crate::model::Item;
use marfa_rules::catalog::Catalog;
use marfa_rules::names::{folded, same};
use marfa_rules::resolve::{FILE_TYPE, dir_of};

pub(crate) fn bytes_of<'a>(item: &'a Item, catalog: &Catalog) -> Option<&'a str> {
    blob_ref_of(catalog, &item.r#type, &item.properties)
}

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
