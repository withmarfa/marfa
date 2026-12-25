//! What an edit is sent on once its item on the server has moved past what the copy showed: `place` decides it as the edit is queued, as the create ahead of it lands, and as the edit ahead of it becomes a conflicted copy.

use marfa_rules::conflict::same;
use rusqlite::Connection;
use serde_json::Value;

use super::settle::{follow_copy, sent_value};
use crate::Result;
use crate::model::{BlockedReason, Edit, Item, ItemState, QueuedWrite, Verdict, WriteKind};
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
        return place_over_own(conn, edit, item);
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

// Text typed over this device's own, where that hides a value of the server's, goes on the version that own text was typed on: the write ahead may never be answered.
fn place_over_own(conn: &Connection, edit: &QueuedWrite, item: &str) -> Result<()> {
    if edit.follows.is_none()
        || store::refused_when_moved(conn, &edit.id)?
        || store::restored::in_folder(conn)?
    {
        return Ok(());
    }
    let (Some(read), Some(beneath)) = (
        store::read_of(conn, &edit.id)?,
        store::beneath_item(conn, item)?,
    ) else {
        return Ok(());
    };
    let read: Value = serde_json::from_str(&read)?;
    let ahead: Vec<QueuedWrite> = store::waiting_writes_for_item(conn, item)?
        .into_iter()
        .take_while(|ahead| ahead.id != edit.id)
        .collect();
    let changed = changes(conn, &edit.id)?.unwrap_or_default();
    let mut hides = false;
    let mut typed_on: Option<Base> = None;
    for (key, was) in read["properties"].as_object().into_iter().flatten() {
        if same(beneath.properties.get(key).unwrap_or(&Value::Null), was) {
            continue;
        }
        let mut first = None;
        for write in &ahead {
            if carried(conn, write, key)?.is_some() {
                first = Base::of(conn, write)?;
                break;
            }
        }
        let Some(first) = first.filter(|on| (1..beneath.version).contains(&on.version)) else {
            continue;
        };
        hides = true;
        if changed.iter().any(|change| change.key == *key)
            && typed_on
                .as_ref()
                .is_none_or(|on| first.version < on.version)
        {
            typed_on = Some(first);
        }
    }
    if !hides {
        return Ok(());
    }
    // Own text sent back as shown is no change, and on the item's version it would replace what it hides.
    let typed_on = typed_on.unwrap_or_else(|| Base {
        version: beneath.version,
        print: beneath.fingerprint(),
    });
    go_on(conn, &edit.id, item, &typed_on)
}

// An edit named read keeps the item's version where the item holds what its editor was shown.
fn go_on(conn: &Connection, id: &str, item: &str, shown_on: &Base) -> Result<()> {
    let held = match store::beneath_item(conn, item)? {
        Some(beneath) => Some(beneath),
        None => store::item_by_id(conn, item)?,
    };
    match held {
        Some(held) => {
            let mut stands = held.properties.clone();
            place(conn, id, &mut stands, &[], &held.as_wire(), shown_on)
        }
        None => shown_on.name_in(conn, id),
    }
}

// What a write sends of a property, a whole edit's removals included.
fn carried(conn: &Connection, write: &QueuedWrite, key: &str) -> Result<Option<Value>> {
    if write.kind != WriteKind::UpdateItem {
        return Ok(None);
    }
    if let Some(sent) = sent_value(&write.body, key) {
        return Ok(Some(sent.clone()));
    }
    if !store::replaces_properties(&write.body) {
        return Ok(None);
    }
    let read: Value = store::read_of(conn, &write.id)?
        .map(|read| serde_json::from_str(&read))
        .transpose()?
        .unwrap_or_default();
    Ok(read["properties"].get(key).map(|_| Value::Null))
}

// This device's own text that the editor of a save said to be read was shown in place of a value of the server's.
pub(crate) struct Over {
    // What the editor was shown of each property the save changes, where all of it is known.
    pub(crate) was: Option<Properties>,
    // The version whose values the person did see.
    shown_on: Base,
    // The conflicted copy that keeps the text.
    copy: Option<String>,
    // The text waited to become a conflicted copy, so the server may not hold the version it was typed on as shown.
    waited: bool,
}

struct Shown {
    was: Option<Value>,
    typed_on: Base,
    copy: Option<(String, Base)>,
    // Neither the queue nor the server holds it apart.
    gone: bool,
}

// `named` is the version the save says it was read at, and `held` the item as the copy holds it. A value the save sends back as shown leaves `edit`.
pub(crate) fn typed_over(
    conn: &Connection,
    held: &Item,
    named: i64,
    edit: &mut Edit,
) -> Result<Option<Over>> {
    let noted = store::own_text_at(conn, &held.id, named)?;
    let waiting = store::waiting_writes_for_item(conn, &held.id)?;
    if noted.is_empty() && waiting.is_empty() {
        return Ok(None);
    }
    let mut over_it = Vec::new();
    for write in waiting {
        if shown_at(conn, &write, named)? {
            over_it.push(write);
        }
    }
    let cleared = edit.clear_properties.iter().map(|key| (key, &Value::Null));
    let sent: Properties = edit
        .properties
        .iter()
        .chain(cleared)
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let mut was = Properties::new();
    let (mut known, mut echoes) = (!edit.replace_properties, false);
    let (mut shown_on, mut copy): (Option<Base>, _) = (None, None);
    for (key, value) in &sent {
        let mut shown = match noted.iter().rfind(|text| text.field == *key) {
            Some(text) => Some(noted_text(conn, held, named, text)?),
            None => None,
        };
        // What was typed over a write that waits yet is the later text, unless it went nowhere.
        if shown.as_ref().is_none_or(|shown| shown.gone) {
            for write in over_it.iter().rev() {
                if let Some(text) = carried(conn, write, key)? {
                    shown = Some(waiting_text(conn, held, write, Some(text))?);
                    break;
                }
            }
        }
        // An edit at the version the copy holds is ordered behind the write it goes on from.
        if named == held.version && shown.as_ref().is_some_and(|shown| !shown.gone) {
            continue;
        }
        let Some(shown) = shown else {
            if named == held.version {
                was.insert(
                    key.clone(),
                    held.properties.get(key).cloned().unwrap_or_default(),
                );
            } else {
                known = false;
            }
            continue;
        };
        if !edit.replace_properties && shown.was.as_ref().is_some_and(|was| same(was, value)) {
            edit.properties.shift_remove(key);
            edit.clear_properties.retain(|cleared| cleared != key);
            echoes = true;
            continue;
        }
        match shown.was {
            Some(text) => {
                was.insert(key.clone(), text);
            }
            None => known = false,
        }
        if shown_on
            .as_ref()
            .is_none_or(|on| shown.typed_on.version < on.version)
        {
            shown_on = Some(shown.typed_on);
        }
        copy = shown.copy.or(copy);
    }
    let Some(shown_on) = shown_on else {
        // The rest was shown as the server held it.
        return Ok((echoes && named < 0).then(|| Over {
            was: None,
            shown_on: Base {
                version: -named,
                print: None,
            },
            copy: None,
            waited: false,
        }));
    };
    let properties_alone = !edit.replace_properties
        && edit.r#type.is_none()
        && edit.tier.is_none()
        && edit.occurred_at.is_none()
        && edit.source_id.is_none();
    Ok(Some(match copy.filter(|_| properties_alone) {
        Some((copy, on)) => Over {
            was: Some(was),
            shown_on: on,
            copy: Some(copy),
            waited: false,
        },
        None => Over {
            was: known.then_some(was),
            shown_on,
            copy: None,
            waited: named <= 0,
        },
    }))
}

// `queue-and-verdicts/restored-edit-holds`
pub(super) fn waits_with_kept(conn: &Connection, edit: &QueuedWrite) -> Result<bool> {
    let Some(item) = edit
        .item_id
        .as_deref()
        .filter(|_| edit.kind == WriteKind::UpdateItem)
    else {
        return Ok(false);
    };
    if !store::restored::edit_kept(conn, item)? {
        return Ok(false);
    }
    let changed = |write: &QueuedWrite| -> Result<Vec<String>> {
        Ok(match changes(conn, &write.id)? {
            Some(changes) => changes.into_iter().map(|change| change.key).collect(),
            None => write.body["properties"]
                .as_object()
                .into_iter()
                .flat_map(|sent| sent.keys().cloned())
                .chain(store::cleared(&write.body).map(str::to_string))
                .collect(),
        })
    };
    let mut held: Vec<String> = Vec::new();
    for ahead in store::waiting_writes_for_item(conn, item)? {
        if ahead.id == edit.id {
            break;
        }
        if ahead.kind != WriteKind::UpdateItem {
            continue;
        }
        let changed = changed(&ahead)?;
        if ahead.blocked_reason() == Some(BlockedReason::ServerRestored)
            || changed.iter().any(|key| held.contains(key))
        {
            held.extend(changed);
        }
    }
    Ok(changed(edit)?.iter().any(|key| held.contains(key)))
}

// Whether the copy showed the item at `named` with the waiting write over it.
fn shown_at(conn: &Connection, write: &QueuedWrite, named: i64) -> Result<bool> {
    let (WriteKind::UpdateItem, Some(base)) = (write.kind, write.base_version) else {
        return Ok(false);
    };
    if store::refused_when_moved(conn, &write.id)? {
        return Ok(false);
    }
    let as_copy = store::restored::waits_as_copy(conn, &write.id)?;
    Ok(if named > 0 {
        !as_copy && (base < named || base == named && said_read(conn, &write.id)?)
    } else {
        as_copy && (named == 0 || base <= -named)
    })
}

// Whether the edit names the version its editor opened the item at.
pub(super) fn said_read(conn: &Connection, id: &str) -> Result<bool> {
    let Some(read) = store::read_of(conn, id)? else {
        return Ok(true);
    };
    let read: Value = serde_json::from_str(&read)?;
    Ok(read["as_read"] == true)
}

fn waiting_text(
    conn: &Connection,
    held: &Item,
    write: &QueuedWrite,
    was: Option<Value>,
) -> Result<Shown> {
    let typed_on = Base::of(conn, write)?.unwrap_or(Base {
        version: held.version,
        print: None,
    });
    let elsewhere = write.item_id.clone().filter(|item| *item != held.id);
    Ok(Shown {
        was,
        copy: elsewhere.map(|copy| (copy, typed_on.clone())),
        typed_on,
        gone: false,
    })
}

fn noted_text(conn: &Connection, held: &Item, named: i64, text: &store::OwnText) -> Result<Shown> {
    let typed_on = Base {
        version: text.base,
        print: text.print.clone(),
    };
    // Which of the two the editor was shown is not known, so the server keeps both and moves on from that version.
    let shown_without = named == held.version || text.also_shown_without_at(named);
    let write = store::queued_write(conn, &text.write)?;
    let mut was = write
        .as_ref()
        .and_then(|write| sent_value(&write.body, &text.field).cloned());
    if let Some(write) =
        write.filter(|write| matches!(write.verdict, None | Some(Verdict::Blocked | Verdict::Dead)))
    {
        let mut shown = waiting_text(conn, held, &write, was)?;
        if shown.copy.is_some() {
            shown.typed_on = typed_on;
            shown.gone = shown_without;
            shown.copy = shown.copy.filter(|_| !shown_without);
        }
        return Ok(shown);
    }
    let Some((receipt, body)) = store::restored::answer_of(conn, &text.write)? else {
        return Ok(Shown {
            was,
            typed_on,
            copy: None,
            gone: true,
        });
    };
    if let Some(body) = body {
        let body: Value = serde_json::from_str(&body)?;
        was = sent_value(&body, &text.field).cloned();
    }
    let copy = match store::restored::copy_answered(conn, &text.write)? {
        Some(copy) => Some((
            copy,
            Base {
                version: 1,
                print: None,
            },
        )),
        None if receipt.id == held.id => None,
        None => receipt.version.map(|version| {
            let print = receipt.fingerprint.clone();
            (receipt.id.clone(), Base { version, print })
        }),
    };
    // Where the item holds that text again, the save goes on from the item.
    let beneath = store::beneath_item(conn, &held.id)?;
    let now = beneath.as_ref().unwrap_or(held).properties.get(&text.field);
    let stands = was
        .as_ref()
        .is_some_and(|was| same(was, now.unwrap_or(&Value::Null)));
    let copy = match copy.filter(|_| !shown_without && !stands) {
        Some((copy, _))
            if store::held_state(conn, &copy)? == Some(ItemState::Trashed.as_str().into()) =>
        {
            None
        }
        copy => copy,
    };
    Ok(Shown {
        was,
        typed_on,
        gone: copy.is_none(),
        copy,
    })
}

// `edit` was queued on the item at the version the copy holds.
pub(crate) fn place_over(
    conn: &Connection,
    edit: &QueuedWrite,
    named: i64,
    over: &Over,
) -> Result<()> {
    let Some(item) = edit.item_id.as_deref() else {
        return Ok(());
    };
    let on = over.copy.as_deref().unwrap_or(item);
    if over.copy.is_some() {
        store::follow_to_copy(conn, &edit.id, on)?;
    }
    if store::restored::waiting_copies(conn, on)?.is_empty() {
        go_on(conn, &edit.id, on, &over.shown_on)?;
        if over.waited {
            keep_if_unshown(conn, &edit.id, &over.shown_on)?;
        }
    } else if let Some(edit) = store::queued_write(conn, &edit.id)? {
        place_queued(conn, &edit)?;
    }
    if over.copy.is_some() {
        store::lay_moved(conn, edit, on)?;
    }
    let sent = edit.body["properties"].as_object();
    let fields: Vec<String> = sent
        .into_iter()
        .flat_map(|sent| sent.keys().cloned())
        .chain(store::cleared(&edit.body).map(str::to_string))
        .collect();
    store::go_on_from(conn, item, named, &fields, &edit.id)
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
            item,
            copy_id,
            kept_on(conn, row, copy, item)?,
            // An item is shown at minus its version while an edit waits to be copied.
            store::ShownAt {
                from: -item.version,
                to: 0,
                then_without: false,
            },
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
