//! What an edit is sent on once its item on the server has moved past what the copy showed: `place` decides it as the edit is queued, as the create ahead of it lands, and as the edit ahead of it becomes a conflicted copy.

use marfa_rules::conflict::same;
use rusqlite::Connection;
use serde_json::Value;

use super::settle::{follow_copy, sent_value};
use crate::Result;
use crate::model::{Item, QueuedWrite, WriteKind};
use crate::store;
use crate::wire::WireItem;

pub(super) type Properties = serde_json::Map<String, Value>;

// What an edit names where the item holds a value its person never saw.
#[derive(Clone)]
pub(crate) struct Base {
    pub(crate) version: i64,
    pub(crate) print: Option<String>,
}

impl Base {
    pub(crate) fn of(conn: &Connection, row: &QueuedWrite) -> Result<Option<Base>> {
        Ok(match (row.kind, row.base_version) {
            (WriteKind::UpdateItem, Some(version)) => Some(Base {
                version,
                print: store::base_fingerprint(conn, &row.id)?,
            }),
            _ => None,
        })
    }

    fn name_in(&self, conn: &Connection, id: &str) -> Result<()> {
        store::note_exact_unshown(conn, id, true)?;
        store::move_edit_printed(conn, id, self.version, None, self.print.as_deref())
    }

    fn is_of(&self, conn: &Connection, id: &str, version: Option<i64>) -> Result<bool> {
        Ok(version == Some(self.version) && store::base_fingerprint(conn, id)? == self.print)
    }
}

// `item` is the item as the server holds it. A value sent back as read is not a change, so it is neither judged nor kept.
pub(super) fn place(
    conn: &Connection,
    id: &str,
    stands: &mut Properties,
    held: &[Properties],
    item: &WireItem,
    unshown: &Base,
) -> Result<()> {
    if !covers_shown(conn, id, stands, held)? {
        return unshown.name_in(conn, id);
    }
    store::restored::forget_recovery(conn, id)?;
    store::note_exact_unshown(conn, id, false)?;
    store::move_edit_printed(
        conn,
        id,
        item.version,
        Some(&item.properties),
        item.fingerprint().as_deref(),
    )
}

struct Change {
    key: String,
    was: Value,
    sent: Value,
}

// `None` for an edit whose editor may not have read what the copy showed.
fn changes(conn: &Connection, id: &str) -> Result<Option<Vec<Change>>> {
    let Some(read) = store::read_of(conn, id)? else {
        return Ok(None);
    };
    let read: Value = serde_json::from_str(&read)?;
    let body: Value = serde_json::from_str(&store::payload_of(conn, id)?)?;
    // A whole edit removes what it leaves out.
    let left_out = store::replaces_properties(&body).then_some(&Value::Null);
    Ok(Some(
        read.get("properties")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(key, was)| Some((key, was, sent_value(&body, key).or(left_out)?)))
            .filter(|(_, was, sent)| !same(sent, was))
            .map(|(key, was, sent)| Change {
                key: key.clone(),
                was: was.clone(),
                sent: sent.clone(),
            })
            .collect(),
    ))
}

// Whether every value the edit replaces in `stands` is one the copy showed, laying the edit over it where so. An edit that is not exact also replaces a value with itself.
fn covers_shown(
    conn: &Connection,
    id: &str,
    stands: &mut Properties,
    held: &[Properties],
) -> Result<bool> {
    let Some(changes) = changes(conn, id)? else {
        return Ok(false);
    };
    let exact = store::refused_when_moved(conn, id)?;
    let shown = changes.iter().all(|Change { key, was, sent }| {
        let now = stands.get(key).unwrap_or(&Value::Null);
        same(now, was)
            || held
                .iter()
                .any(|held| held.get(key).is_some_and(|held| same(now, held)))
            || !exact && same(now, sent)
    });
    if shown {
        for Change { key, sent, .. } in changes {
            if sent.is_null() {
                stands.shift_remove(&key);
            } else {
                stands.insert(key, sent);
            }
        }
    }
    Ok(shown)
}

// While an edit of the item waits to become a conflicted copy, the copy shows its text over the server's, so a later edit is judged by the server's.
pub(crate) fn place_queued(conn: &Connection, edit: &QueuedWrite) -> Result<()> {
    let Some(item) = edit.item_id.as_deref() else {
        return Ok(());
    };
    let copies = store::restored::waiting_copies(conn, item)?;
    let Some(last) = copies.last() else {
        return Ok(());
    };
    let changed: Vec<String> = changes(conn, &edit.id)?
        .into_iter()
        .flatten()
        .map(|change| change.key)
        .collect();
    let mut ahead = last;
    for copy in copies.iter().rev() {
        let made = changes(conn, &copy.id)?.unwrap_or_default();
        if made.iter().any(|change| changed.contains(&change.key)) {
            ahead = copy;
            break;
        }
    }
    let Some(unshown) = Base::of(conn, ahead)? else {
        return Ok(());
    };
    let Some(beneath) = store::beneath_item(conn, item)? else {
        unshown.name_in(conn, &edit.id)?;
        return keep_if_unshown(conn, &edit.id, &unshown);
    };
    let mut stands = beneath.properties.clone();
    for row in store::waiting_writes_for_item(conn, item)? {
        if row.kind == WriteKind::UpdateItem
            && row.id != edit.id
            && !copies.iter().any(|copy| copy.id == row.id)
        {
            covers_shown(conn, &row.id, &mut stands, &[])?;
        }
    }
    place(
        conn,
        &edit.id,
        &mut stands,
        &[],
        &beneath.as_wire(),
        &unshown,
    )?;
    keep_if_unshown(conn, &edit.id, &unshown)
}

// An edit made on text the item no longer shows names the item with the edit on it, which the server cannot match unless it holds just that.
pub(crate) fn keep_late(conn: &Connection, edit: &QueuedWrite) -> Result<()> {
    if let (Some(item), Some(version)) = (edit.item_id.as_deref(), edit.base_version) {
        let print = store::item_by_id(conn, item)?.and_then(|laid| laid.fingerprint());
        Base { version, print }.name_in(conn, &edit.id)?;
        store::restored::keep_unproven(conn, edit)?;
    }
    Ok(())
}

// It becomes a conflicted copy unless the server proves `unshown`, as a released edit does. An exact edit is refused there instead.
fn keep_if_unshown(conn: &Connection, id: &str, unshown: &Base) -> Result<()> {
    if let Some(edit) = store::queued_write(conn, id)?
        && unshown.is_of(conn, id, edit.base_version)?
        && !store::restored::kept_otherwise(conn, id)?
        && !store::refused_when_moved(conn, id)?
    {
        store::restored::keep_unproven(conn, &edit)?;
    }
    Ok(())
}

// Only while the copy holds the item, which a conflicted copy is made from: with none, the edit would be moved onto what the item holds now.
pub(crate) fn decide_edits_behind(
    conn: &Connection,
    row: &QueuedWrite,
    item: &str,
    unshown: &Base,
) -> Result<()> {
    if !store::item_held(conn, item)? || store::restored::in_folder(conn)? {
        return Ok(());
    }
    for (id, _) in store::edits_behind(conn, row, item)? {
        keep_if_unshown(conn, &id, unshown)?;
    }
    Ok(())
}

// `kept` is what the server took `row` as, and its ID. `None` where the item holds what `row` sent.
pub(crate) fn place_edits_behind(
    conn: &Connection,
    row: &QueuedWrite,
    kept: Option<(&Item, &str)>,
    item: &WireItem,
    unshown: &Base,
) -> Result<()> {
    if store::restored::in_folder(conn)? {
        return Ok(());
    }
    if let Some((copy, copy_id)) = kept {
        follow_copy(
            conn,
            row,
            &item.id,
            copy_id,
            kept_on(conn, row, copy, item)?,
        )?;
    }
    let mut stands = item.properties.clone();
    for (id, version) in store::edits_behind(conn, row, &item.id)? {
        if unshown.is_of(conn, &id, version)? {
            place(conn, &id, &mut stands, &[], item, unshown)?;
        } else {
            covers_shown(conn, &id, &mut stands, &[])?;
        }
    }
    Ok(())
}

fn kept_on(
    conn: &Connection,
    row: &QueuedWrite,
    copy: &Item,
    item: &WireItem,
) -> Result<Properties> {
    let was = match store::read_of(conn, &row.id)? {
        Some(read) => serde_json::from_str::<Value>(&read)?
            .get("properties")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default(),
        None => copy
            .properties
            .keys()
            .map(|key| {
                let was = item.properties.get(key).cloned().unwrap_or_default();
                (key.clone(), was)
            })
            .collect(),
    };
    // The server gives the copy no link (`items/link-keep-both`).
    let link = store::link_field(conn, &copy.r#type)?;
    Ok(was
        .iter()
        .map(|(key, was)| (key, was, copy.properties.get(key).unwrap_or(&Value::Null)))
        .filter(|(_, was, kept)| !same(was, kept))
        .map(|(key, _, kept)| {
            let kept = if link.as_ref() == Some(key) {
                &Value::Null
            } else {
                kept
            };
            (key.clone(), kept.clone())
        })
        .collect())
}
