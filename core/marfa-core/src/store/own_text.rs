//! Which versions of an item an editor was shown with this device's own text over a value of the server's. Noted as the write that carried the text leaves the item: until then the queue shows it.

use super::covered::edit_fields;
use super::meta::{meta_delete, meta_delete_under, meta_get, meta_set};
use super::queue::base_fingerprint;
use super::stamps::{beneath_item, held_version};
use super::verdicts::read_of;
use super::write_state::refused_when_moved;
use crate::error::CoreError;
use crate::model::{QueuedWrite, WriteKind};
use marfa_rules::conflict::same;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const OWN_TEXT: &str = "own_text/";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct OwnText {
    pub(crate) field: String,
    // The latest write that carried it.
    pub(crate) write: String,
    // The version it was typed on, and its fingerprint.
    pub(crate) base: i64,
    pub(crate) print: Option<String>,
    shown: ShownAt,
}

// The versions an item was shown at with a write over it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(crate) struct ShownAt {
    pub(crate) from: i64,
    pub(crate) to: i64,
    // The item is shown at `to` without the write too.
    pub(crate) then_without: bool,
}

impl ShownAt {
    fn at(&self, version: i64) -> bool {
        (self.from..=self.to).contains(&version)
    }
}

impl OwnText {
    pub(crate) fn also_shown_without_at(&self, version: i64) -> bool {
        self.shown.then_without && version == self.shown.to
    }
}

fn noted(conn: &Connection, item: &str) -> Result<Vec<OwnText>, CoreError> {
    Ok(meta_get(conn, &format!("{OWN_TEXT}{item}"))?
        .map(|noted| serde_json::from_str(&noted))
        .transpose()?
        .unwrap_or_default())
}

fn keep(conn: &Connection, item: &str, noted: &[OwnText]) -> Result<(), CoreError> {
    let noted = serde_json::to_string(noted)?;
    meta_set(conn, &format!("{OWN_TEXT}{item}"), &noted)
}

// The item was shown with each of `fields` as the write beside it carries it, typed on the version `write` names.
pub(crate) fn note_own_text(
    conn: &Connection,
    write: &QueuedWrite,
    fields: impl IntoIterator<Item = (String, String)>,
    shown: ShownAt,
) -> Result<(), CoreError> {
    let (Some(item), Some(base)) = (write.item_id.as_deref(), write.base_version) else {
        return Ok(());
    };
    if shown.from > shown.to {
        return Ok(());
    }
    let print = base_fingerprint(conn, &write.id)?;
    let mut texts = noted(conn, item)?;
    for (field, latest) in fields {
        texts.retain(|text| {
            text.field != field || !(shown.at(text.shown.from) && shown.at(text.shown.to))
        });
        texts.push(OwnText {
            field,
            write: latest,
            base,
            print: print.clone(),
            shown,
        });
    }
    keep(conn, item, &texts)
}

// Called before the write is taken off the item, or let go to ask for a conflicted copy. `next` is the version the item is then shown at.
pub(crate) fn note_shown_now(
    conn: &Connection,
    write: &QueuedWrite,
    next: Option<i64>,
) -> Result<(), CoreError> {
    let (WriteKind::UpdateItem, Some(item), Some(base)) =
        (write.kind, write.item_id.as_deref(), write.base_version)
    else {
        return Ok(());
    };
    let Some(version) = held_version(conn, item)?.filter(|version| *version > base) else {
        return Ok(());
    };
    if refused_when_moved(conn, &write.id)? || super::restored::in_folder(conn)? {
        return Ok(());
    }
    let beneath = beneath_item(conn, item)?;
    let read: Value = read_of(conn, &write.id)?
        .map(|read| serde_json::from_str(&read))
        .transpose()?
        .unwrap_or_default();
    let hides = |field: &String| {
        let Some(beneath) = &beneath else {
            return true;
        };
        let now = beneath.properties.get(field).unwrap_or(&Value::Null);
        let sent = &write.body["properties"][field];
        let was = read["properties"].get(field);
        !same(now, sent) && was.is_none_or(|was| !same(now, was) && !same(sent, was))
    };
    let fields = edit_fields(conn, write)?
        .into_iter()
        .filter_map(|(property, field)| property.then_some(field))
        .filter(hides)
        .map(|field| (field, write.id.clone()));
    let shown = ShownAt {
        from: base + 1,
        to: version,
        then_without: next.is_none_or(|next| next <= version),
    };
    note_own_text(conn, write, fields, shown)
}

// The latest last.
pub(crate) fn own_text_at(
    conn: &Connection,
    item: &str,
    named: i64,
) -> Result<Vec<OwnText>, CoreError> {
    let mut texts = noted(conn, item)?;
    texts.retain(|text| text.shown.at(named));
    Ok(texts)
}

// An editor that goes on naming `named` shows what `write` carries of `fields` from now on.
pub(crate) fn go_on_from(
    conn: &Connection,
    item: &str,
    named: i64,
    fields: &[String],
    write: &str,
) -> Result<(), CoreError> {
    let mut texts = noted(conn, item)?;
    let Some(any) = texts.iter().rfind(|text| text.shown.at(named)).cloned() else {
        return Ok(());
    };
    for field in fields {
        let known = texts
            .iter_mut()
            .rfind(|text| text.field == *field && text.shown.at(named));
        match known {
            Some(text) => text.write = write.into(),
            None => texts.push(OwnText {
                field: field.clone(),
                write: write.into(),
                ..any.clone()
            }),
        }
    }
    keep(conn, item, &texts)
}

// Once the copy is built from another instance, where a version names other text.
pub(crate) fn forget_own_text(conn: &Connection) -> Result<(), CoreError> {
    meta_delete_under(conn, OWN_TEXT)
}

pub(super) fn forget_own_text_of(conn: &Connection, item: &str) -> Result<(), CoreError> {
    meta_delete(conn, &format!("{OWN_TEXT}{item}"))
}
