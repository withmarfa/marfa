//! The versions an item was shown at with this device's own text in place of the server's. A version is noted for a property only if the copy answered a read at it with the value of a waiting write of this device's, or a save said to be read there made that write. While the write waits, the queue shows it.

use super::catalog::link_field;
use super::covered::{edit_fields, uncovered_fields};
use super::meta::{meta_delete, meta_delete_under, meta_get, meta_set};
use super::queue::{base_fingerprint, waiting_writes, waiting_writes_for_item};
use super::restored::{in_folder, waits_as_copy};
use super::stamps::{beneath_item, held_version};
use super::verdicts::{Answered, read_of};
use super::write_state::{read_at, record_read_at, refused_when_moved, unsent};
use crate::error::CoreError;
use crate::model::{QueuedWrite, Verdict, WriteKind};
use crate::wire::WireItem;
use marfa_rules::conflict::{Strategy, same};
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
    from: i64,
    to: i64,
    // No conflicted copy keeps it, or the item was shown at these versions without it too.
    pub(crate) gone: bool,
}

impl OwnText {
    fn at(&self, version: i64) -> bool {
        (self.from..=self.to).contains(&version)
    }
}

// The versions an item has been shown at with a waiting write over it.
pub(crate) struct ShownOver {
    // Where the editor of a save said to be read went on from.
    named: Option<i64>,
    from: i64,
    to: i64,
    // The item stood at `from` before the write came.
    joined: bool,
}

impl ShownOver {
    pub(crate) fn at(&self, version: i64) -> bool {
        self.named == Some(version) || (self.from..=self.to).contains(&version)
    }
}

pub(crate) fn waits(write: &QueuedWrite) -> bool {
    matches!(write.verdict, None | Some(Verdict::Blocked | Verdict::Dead))
}

pub(crate) fn shown_over(
    conn: &Connection,
    write: &QueuedWrite,
) -> Result<Option<ShownOver>, CoreError> {
    let (WriteKind::UpdateItem, Some(item), Some(base)) =
        (write.kind, write.item_id.as_deref(), write.base_version)
    else {
        return Ok(None);
    };
    let Some(held) = held_version(conn, item)? else {
        return Ok(None);
    };
    if refused_when_moved(conn, &write.id)? || in_folder(conn)? {
        return Ok(None);
    }
    let read = read_at(conn, &write.id)?;
    // An item is shown at minus its version while an edit waits to be copied.
    if waits_as_copy(conn, &write.id)? {
        return Ok(Some(ShownOver {
            named: read.map(|(named, _)| named),
            from: -held,
            to: read.map_or(0, |(_, laid)| -laid),
            joined: false,
        }));
    }
    let named = match read {
        Some((named, _)) => Some(named),
        None => said_read(conn, &write.id)?.then_some(base),
    };
    Ok(Some(ShownOver {
        named,
        from: read.map_or(base + 1, |(_, laid)| laid),
        to: held,
        joined: read.is_some(),
    }))
}

// Whether the edit names the version its editor opened the item at.
pub(crate) fn said_read(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    let Some(read) = read_of(conn, id)? else {
        return Ok(true);
    };
    let read: Value = serde_json::from_str(&read)?;
    Ok(read["as_read"] == true)
}

fn noted(conn: &Connection, item: &str) -> Result<Vec<OwnText>, CoreError> {
    Ok(meta_get(conn, &format!("{OWN_TEXT}{item}"))?
        .map(|noted| serde_json::from_str(&noted))
        .transpose()?
        .unwrap_or_default())
}

fn keep(conn: &Connection, item: &str, noted: &[OwnText]) -> Result<(), CoreError> {
    if noted.is_empty() {
        return Ok(());
    }
    let noted = serde_json::to_string(noted)?;
    meta_set(conn, &format!("{OWN_TEXT}{item}"), &noted)
}

fn push(texts: &mut Vec<OwnText>, next: OwnText) {
    if next.from <= next.to {
        texts.retain(|text| text.field != next.field || text.from < next.from || text.to > next.to);
        texts.push(next);
    }
}

// The conflicted copy a write's text goes to.
pub(crate) struct KeptApart {
    // Each property it keeps, or all the write changes.
    pub(crate) fields: Option<Vec<String>>,
    // The version the item is shown at without the write.
    pub(crate) left: Option<i64>,
    // The writes whose text it keeps already, which `write` was typed over.
    pub(crate) ahead: Vec<String>,
}

impl KeptApart {
    pub(super) fn by(
        conn: &Connection,
        answered: &Answered<'_>,
    ) -> Result<Option<Self>, CoreError> {
        if answered.verdict != Verdict::Conflicted {
            return Ok(None);
        }
        let answer: Value = answered
            .answer
            .map(serde_json::from_str)
            .transpose()?
            .unwrap_or_default();
        // The server gives the copy no link (`items/link-keep-both`).
        let link = match answer["item"]["type"].as_str() {
            Some(r#type) => link_field(conn, r#type)?,
            None => None,
        };
        let strategy = answer["conflict_resolution"]["strategy"].as_object();
        let keeps = |(field, strategy): (&String, &Value)| {
            (strategy == Strategy::KeepBothCopies.word() && link.as_ref() != Some(field))
                .then(|| field.clone())
        };
        Ok(Some(KeptApart {
            fields: strategy.map(|strategy| strategy.iter().filter_map(keeps).collect()),
            left: answer["item"]["version"].as_i64(),
            ahead: Vec::new(),
        }))
    }
}

// Call in the transaction that takes `write` off the item or lets it wait to become a conflicted copy, before it does: the stream can move the item as soon as that commits.
pub(crate) fn note_own_text(
    conn: &Connection,
    write: &QueuedWrite,
    apart: Option<&KeptApart>,
) -> Result<(), CoreError> {
    let Some(shown) = shown_over(conn, write)?.filter(|_| waits(write)) else {
        return Ok(());
    };
    let (Some(item), Some(base)) = (write.item_id.as_deref(), write.base_version) else {
        return Ok(());
    };
    // A save at a version below 0 that nothing notes becomes a copy of its own.
    if apart.is_none() && (shown.from > shown.to || shown.from < 0) {
        return Ok(());
    }
    let beneath = beneath_item(conn, item)?;
    let read: Value = read_of(conn, &write.id)?
        .map(|read| serde_json::from_str(&read))
        .transpose()?
        .unwrap_or_default();
    let fields = match write.verdict {
        Some(_) => uncovered_fields(conn, write)?.unwrap_or_default(),
        None => edit_fields(conn, write)?,
    };
    let print = base_fingerprint(conn, &write.id)?;
    let mut texts = noted(conn, item)?;
    for (_, field) in fields.into_iter().filter(|(property, _)| *property) {
        let sent = &write.body["properties"][&field];
        let was = read["properties"].get(&field);
        if was.is_some_and(|was| same(sent, was)) {
            continue;
        }
        let kept = apart
            .filter(|apart| (apart.fields.as_ref()).is_none_or(|fields| fields.contains(&field)));
        let now = beneath
            .as_ref()
            .map(|beneath| beneath.properties.get(&field).unwrap_or(&Value::Null));
        let over = now.is_none_or(|now| !same(now, sent));
        let unread = now.zip(was).is_none_or(|(now, was)| !same(now, was));
        if kept.is_none() && !(over && unread) {
            continue;
        }
        for text in &mut texts {
            if text.field == field && kept.is_some_and(|kept| kept.ahead.contains(&text.write)) {
                text.write.clone_from(&write.id);
            }
        }
        let mut note = |from: i64, to: i64, gone: bool| {
            let text = OwnText {
                field: field.clone(),
                write: write.id.clone(),
                base,
                print: print.clone(),
                from,
                to,
                gone,
            };
            push(&mut texts, text);
        };
        if over {
            note(shown.from, shown.to, kept.is_none());
        }
        let Some(kept) = kept else {
            continue;
        };
        if over && shown.joined {
            note(shown.from, shown.from, true);
        }
        // The item still shown at the version last held, without the write.
        let still =
            (shown.to > 0 && kept.left.is_none_or(|left| left <= shown.to)).then_some(shown.to);
        if over && let Some(still) = still {
            note(still, still, true);
        }
        if let Some(named) = shown.named {
            note(named, named, still == Some(named));
        }
    }
    keep(conn, item, &texts)
}

// The latest last.
pub(crate) fn own_text_at(
    conn: &Connection,
    item: &str,
    named: i64,
) -> Result<Vec<OwnText>, CoreError> {
    let mut texts = noted(conn, item)?;
    texts.retain(|text| text.at(named));
    Ok(texts)
}

// Whether an event that changes nothing but the version came before the answer of an edit sent, as a conflict's can. The answer brings that version, which would otherwise be shown with the edit over it and then without.
pub(crate) fn awaits_own_conflict(conn: &Connection, item: &WireItem) -> Result<bool, CoreError> {
    let Some(beneath) = beneath_item(conn, &item.id)? else {
        return Ok(false);
    };
    if item.version <= beneath.version
        || item.fingerprint() != beneath.fingerprint()
        || in_folder(conn)?
    {
        return Ok(false);
    }
    for write in waiting_writes_for_item(conn, &item.id)? {
        if write.kind == WriteKind::UpdateItem
            && write.verdict.is_none()
            && !unsent(conn, &write.id)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

// An editor that goes on naming `named` shows what `write` carries of `fields` from now on. Where `write` followed that text to its conflicted copy, so does every version that showed it.
pub(crate) fn go_on_from(
    conn: &Connection,
    item: &str,
    named: i64,
    fields: &[String],
    write: &str,
    followed: bool,
) -> Result<(), CoreError> {
    let mut texts = noted(conn, item)?;
    let Some(any) = texts.iter().rfind(|text| text.at(named)).cloned() else {
        return Ok(());
    };
    for field in fields {
        let known = texts
            .iter()
            .rfind(|text| text.field == *field && text.at(named))
            .cloned();
        match known {
            Some(known) if followed => (texts.iter_mut())
                .filter(|text| text.field == *field && text.write == known.write)
                .for_each(|text| text.write = write.into()),
            known => {
                let next = OwnText {
                    field: field.clone(),
                    write: write.into(),
                    from: named,
                    to: named,
                    ..known.unwrap_or_else(|| any.clone())
                };
                push(&mut texts, next);
            }
        }
    }
    keep(conn, item, &texts)
}

// Once the versions noted can name other text: the copy is built from another instance, or the server went back. What waits has been shown only from the version now held on.
pub(crate) fn forget_own_text(conn: &Connection) -> Result<(), CoreError> {
    meta_delete_under(conn, OWN_TEXT)?;
    for write in waiting_writes(conn)? {
        if write.kind == WriteKind::UpdateItem
            && let Some(item) = write.item_id.as_deref()
            && let Some(held) = held_version(conn, item)?
        {
            record_read_at(conn, &write.id, 0, held)?;
        }
    }
    Ok(())
}

pub(super) fn forget_own_text_of(conn: &Connection, item: &str) -> Result<(), CoreError> {
    meta_delete(conn, &format!("{OWN_TEXT}{item}"))
}
