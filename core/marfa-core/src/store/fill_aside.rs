//! `device/shown-set-aside`. Compared with no restore found, another client's edge move or purge would read as a loss.

use std::collections::BTreeSet;

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

use super::covered::tag_targets;
use super::queue::{untaken_create_for_edge, untaken_creates_for_item};
use super::reads::{Unreadable, edge_by_id_with, edges_by_ids_with, items_by_ids_with};
use super::restored::{
    before_fill, beneath_edges, beneath_items, edge_answer, in_folder, item_receipts, named_kept,
    restore_held, subject_name, subject_named,
};
use super::stamps::{Stamp, beneath_edge, beneath_item};
use crate::error::CoreError;
use crate::model::{Draft, Edge, Item, QueuedWrite, Subject, WriteKind};
use crate::reach::Readable;
use crate::wire::{EventPayload, WireEdge, WireItem};

pub(crate) fn hold(conn: &Connection, other_reach: Option<&Readable>) -> Result<(), CoreError> {
    // `folder-setup/restored-stops`: a folder puts nothing back.
    if in_folder(conn)? {
        return Ok(());
    }
    before_fill(conn)?;
    take_later(conn)?;
    if let Some(reach) = other_reach {
        let_go_unread(conn, reach)?;
    }
    let mut held = conn.prepare("SELECT 1 FROM fill_aside WHERE subject = ?1 AND id = ?2")?;
    let (mut items, mut edge_ids) = (Vec::new(), Vec::new());
    for (subject, id) in named_kept(conn)? {
        if !held.exists(params![subject_name(subject), id])? {
            match subject {
                Subject::Item => items.push(id),
                Subject::Edge => edge_ids.push(id),
            }
        }
    }
    let reads = |item_type: Option<&str>, edge_type: Option<&str>| {
        other_reach.is_none_or(|reach| read_by(reach, item_type, edge_type))
    };
    // A row that does not read must not stop the fill that replaces it.
    let mut unreadable = Unreadable::Keep(Default::default());
    beneath_items(conn, &items, &mut unreadable, |item| {
        if !item.r#type.starts_with("system.") && reads(Some(&item.r#type), None) {
            put_item(conn, &item)?;
        }
        Ok(())
    })?;
    let mut edges = Vec::new();
    for edge in edges_by_ids_with(conn, &edge_ids, &mut unreadable)? {
        let from_type = item_type(conn, &edge.from_id)?;
        if unreadable.why(&edge.id).is_none() && reads(from_type.as_deref(), Some(&edge.edge_type))
        {
            edges.push((edge.id, edge.from_id, edge.to_id));
        }
    }
    beneath_edges(conn, edges, |edge| put_edge(conn, &edge))?;
    crate::restored_rows::aside::hold_for_fill(conn, other_reach)
}

// An item type the copy did not hold is left to the comparison, which asks the server.
fn read_by(reach: &Readable, item_type: Option<&str>, edge_type: Option<&str>) -> bool {
    item_type.is_none_or(|held| reach.reads_type(held))
        && edge_type.is_none_or(|held| reach.reads_edge_type(held))
}

pub(super) fn promote(conn: &Connection) -> Result<(), CoreError> {
    take_later(conn)?;
    for (subject, id, row) in rows(conn)? {
        let waits = match subject {
            Subject::Item => !untaken_creates_for_item(conn, &id)?.is_empty(),
            Subject::Edge => {
                let edge: Edge = serde_json::from_str(&row)?;
                !untaken_create_for_edge(conn, &id)?.is_empty()
                    || !untaken_creates_for_item(conn, &edge.from_id)?.is_empty()
                    || !untaken_creates_for_item(conn, &edge.to_id)?.is_empty()
            }
        };
        if waits {
            let_go(conn, subject, &id)?;
        }
    }
    conn.execute_batch(
        "INSERT OR REPLACE INTO held_back (subject, id, row) SELECT subject, id, row FROM fill_aside;
         DELETE FROM fill_aside;",
    )?;
    crate::restored_rows::aside::promote(conn)
}

// Any other row a part-filled copy holds may come from a restored server.
fn take_later(conn: &Connection) -> Result<(), CoreError> {
    for (subject, id, row) in rows(conn)? {
        match subject {
            Subject::Item => {
                let Some(now) = copy_item(conn, &id)? else {
                    continue;
                };
                let (at, aside) = (At::item(&now), At::item(&serde_json::from_str(&row)?));
                if at.replaces(&aside)
                    && (at.stamp.version == aside.stamp.version
                        || item_receipts(conn, &id)?
                            .iter()
                            .any(|own| at.answers(own.content_answered())))
                {
                    put_item(conn, &now)?;
                }
            }
            Subject::Edge => {
                let Some(now) = copy_edge(conn, &id)? else {
                    continue;
                };
                let (at, aside) = (At::edge(&now), At::edge(&serde_json::from_str(&row)?));
                if at.replaces(&aside)
                    && (at.stamp.version == aside.stamp.version
                        || edge_answer(conn, &id)?.is_some_and(|own| at.answers(own.answered())))
                {
                    put_edge(conn, &now)?;
                }
            }
        }
    }
    Ok(())
}

struct At {
    stamp: Stamp,
    print: Option<String>,
}

impl At {
    fn item(item: &Item) -> Self {
        Self {
            stamp: Stamp {
                version: item.version,
                updated_at: item.updated_at.clone(),
            },
            print: item.fingerprint(),
        }
    }

    fn edge(edge: &Edge) -> Self {
        Self {
            stamp: Stamp {
                version: edge.version,
                updated_at: edge.updated_at.clone(),
            },
            print: Some(edge.fingerprint()),
        }
    }

    fn replaces(&self, aside: &At) -> bool {
        self.stamp.later_than(&aside.stamp)
            && (self.stamp.version > aside.stamp.version
                || self.print.is_some() && self.print == aside.print)
    }

    fn answers(&self, own: Option<(i64, &str)>) -> bool {
        own.is_some_and(|(version, print)| {
            version == self.stamp.version && self.print.as_deref() == Some(print)
        })
    }
}

fn copy_item(conn: &Connection, id: &str) -> Result<Option<Item>, CoreError> {
    if let Some(item) = beneath_item(conn, id)? {
        return Ok(Some(item));
    }
    let mut unreadable = Unreadable::Keep(Default::default());
    let held = items_by_ids_with(conn, &[id.to_string()], &mut unreadable)?.pop();
    Ok(held.filter(|_| unreadable.why(id).is_none()))
}

fn copy_edge(conn: &Connection, id: &str) -> Result<Option<Edge>, CoreError> {
    if let Some(edge) = beneath_edge(conn, id)? {
        return Ok(Some(edge));
    }
    let mut unreadable = Unreadable::Keep(Default::default());
    let held = edge_by_id_with(conn, id, &mut unreadable)?;
    Ok(held.filter(|_| unreadable.why(id).is_none()))
}

// The fill may never bring the row as answered, or may bring another writer's version over it.
pub(super) fn take_answer(
    conn: &Connection,
    write: &QueuedWrite,
    subject: Subject,
    id: &str,
    removal: bool,
    answered: Option<&Value>,
) -> Result<(), CoreError> {
    if !filling(conn)? {
        return Ok(());
    }
    let row = answered.and_then(|answered| answered.get(subject_name(subject)));
    match (subject, row) {
        (Subject::Item, Some(row)) => match serde_json::from_value::<WireItem>(row.clone()) {
            Ok(item) if !item.r#type.starts_with("system.") => take_item(conn, write, item),
            _ => Ok(()),
        },
        (Subject::Edge, Some(row)) => match serde_json::from_value::<WireEdge>(row.clone()) {
            Ok(edge) => take_edge(conn, edge),
            Err(_) => Ok(()),
        },
        (Subject::Item, None) if removal => {
            conn.prepare_cached(
                "UPDATE fill_aside SET row = json_set(row, '$.state', 'trashed')
                  WHERE subject = 'item' AND id = ?1",
            )?
            .execute([id])?;
            Ok(())
        }
        (Subject::Edge, None) if removal => let_go(conn, subject, id),
        _ => Ok(()),
    }
}

// Once a restore is found, an answer can be the restored server's.
fn filling(conn: &Connection) -> Result<bool, CoreError> {
    Ok(!in_folder(conn)? && !super::hydrated(conn)? && !restore_held(conn)?)
}

fn take_item(conn: &Connection, write: &QueuedWrite, wire: WireItem) -> Result<(), CoreError> {
    let edges = wire.edges.clone();
    let Ok(mut item) = Item::from_wire(wire, Vec::new()) else {
        return Ok(());
    };
    // A move of state answers with the content the server holds, which can be another writer's or from before a restore.
    let moves_state = matches!(
        write.kind,
        WriteKind::RestoreItem | WriteKind::TransitionItem
    );
    let held = match aside::<Item>(conn, Subject::Item, &item.id)? {
        None if moves_state => copy_item(conn, &item.id)?,
        aside => aside,
    };
    match held {
        Some(mut aside) if moves_state => {
            let at = |updated_at: &str| Stamp {
                version: 0,
                updated_at: updated_at.into(),
            };
            if !at(&aside.updated_at).later_than(&at(&item.updated_at)) {
                aside.move_to(item.state, &item.updated_at);
                aside.updated_at = item.updated_at;
                put_item(conn, &aside)?;
            }
        }
        Some(aside) => {
            if At::item(&item).replaces(&At::item(&aside)) {
                item.tags = aside.tags;
                put_item(conn, &item)?;
            }
        }
        None => {
            item.tags = copy_item(conn, &item.id)?.map_or(Vec::new(), |held| held.tags);
            put_item(conn, &item)?;
        }
    }
    if write.kind == WriteKind::CreateItem {
        let carried = Draft::from_payload(&write.body.to_string())?.edge_pairs();
        for edge in edges
            .into_iter()
            .flatten()
            .flat_map(|(_, block)| block.data)
        {
            if carried.contains(&(edge.edge_type.clone(), edge.to_id.clone())) {
                take_edge(conn, edge)?;
            }
        }
    }
    Ok(())
}

fn take_edge(conn: &Connection, edge: WireEdge) -> Result<(), CoreError> {
    let edge = Edge::from(edge);
    let aside: Option<Edge> = aside(conn, Subject::Edge, &edge.id)?;
    if aside.is_none_or(|aside| At::edge(&edge).replaces(&At::edge(&aside))) {
        put_edge(conn, &edge)?;
    }
    Ok(())
}

pub(super) fn take_tags(conn: &Connection, write: &QueuedWrite) -> Result<(), CoreError> {
    let Some(id) = write.item_id.as_deref() else {
        return Ok(());
    };
    if !filling(conn)? {
        return Ok(());
    }
    let Some(mut item) = aside::<Item>(conn, Subject::Item, id)? else {
        return Ok(());
    };
    let named = tag_targets(write);
    item.tags
        .retain(|tag| write.kind != WriteKind::ReplaceTags && !named.contains(tag));
    if write.kind != WriteKind::RemoveTag {
        item.tags.extend(named);
    }
    put_item(conn, &item)
}

pub(crate) fn let_go_removed(conn: &Connection, payload: &EventPayload) -> Result<(), CoreError> {
    match (&payload.item, &payload.edge) {
        (Some(item), _) => {
            let_go(conn, Subject::Item, &item.id)?;
            crate::restored_rows::aside::let_go_item(conn, &item.id)
        }
        (None, Some(edge)) => let_go(conn, Subject::Edge, &edge.id),
        (None, None) => Ok(()),
    }
}

pub(super) fn types(conn: &Connection) -> Result<(BTreeSet<String>, BTreeSet<String>), CoreError> {
    let mut types = (crate::restored_rows::aside::types(conn)?, BTreeSet::new());
    for (item_type, edge_type) in type_pairs(conn)? {
        types.0.extend(item_type);
        types.1.extend(edge_type);
    }
    Ok(types)
}

type ItemAndEdgeType = (Option<String>, Option<String>);

fn type_pairs(conn: &Connection) -> Result<Vec<ItemAndEdgeType>, CoreError> {
    Ok(conn
        .prepare("SELECT DISTINCT item_type, edge_type FROM fill_aside")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?)
}

fn let_go_unread(conn: &Connection, reach: &Readable) -> Result<(), CoreError> {
    for (item_type, edge_type) in type_pairs(conn)? {
        if !read_by(reach, item_type.as_deref(), edge_type.as_deref()) {
            conn.execute(
                "DELETE FROM fill_aside WHERE item_type IS ?1 AND edge_type IS ?2",
                params![item_type, edge_type],
            )?;
        }
    }
    Ok(())
}

fn rows(conn: &Connection) -> Result<Vec<(Subject, String, String)>, CoreError> {
    let rows = conn
        .prepare("SELECT subject, id, row FROM fill_aside")?
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter()
        .map(|(subject, id, row)| Ok((subject_named(&subject)?, id, row)))
        .collect()
}

fn aside<T: serde::de::DeserializeOwned>(
    conn: &Connection,
    subject: Subject,
    id: &str,
) -> Result<Option<T>, CoreError> {
    let row: Option<String> = conn
        .prepare_cached("SELECT row FROM fill_aside WHERE subject = ?1 AND id = ?2")?
        .query_row(params![subject_name(subject), id], |row| row.get(0))
        .optional()?;
    Ok(row.map(|row| serde_json::from_str(&row)).transpose()?)
}

fn put_item(conn: &Connection, item: &Item) -> Result<(), CoreError> {
    put(
        conn,
        Subject::Item,
        &item.id,
        (Some(&item.r#type), None),
        &serde_json::to_string(item)?,
    )
}

fn put_edge(conn: &Connection, edge: &Edge) -> Result<(), CoreError> {
    put(
        conn,
        Subject::Edge,
        &edge.id,
        (
            item_type(conn, &edge.from_id)?.as_deref(),
            Some(&edge.edge_type),
        ),
        &serde_json::to_string(edge)?,
    )
}

fn put(
    conn: &Connection,
    subject: Subject,
    id: &str,
    (item_type, edge_type): (Option<&str>, Option<&str>),
    row: &str,
) -> Result<(), CoreError> {
    conn.prepare_cached(
        "INSERT INTO fill_aside (subject, id, item_type, edge_type, row) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (subject, id) DO UPDATE SET
           item_type = coalesce(excluded.item_type, item_type),
           edge_type = excluded.edge_type, row = excluded.row",
    )?
    .execute(params![
        subject_name(subject),
        id,
        item_type,
        edge_type,
        row
    ])?;
    Ok(())
}

fn let_go(conn: &Connection, subject: Subject, id: &str) -> Result<(), CoreError> {
    conn.prepare_cached("DELETE FROM fill_aside WHERE subject = ?1 AND id = ?2")?
        .execute(params![subject_name(subject), id])?;
    Ok(())
}

// A fill can have cleared the from item and set it aside.
fn item_type(conn: &Connection, id: &str) -> Result<Option<String>, CoreError> {
    Ok(conn
        .prepare_cached(
            "SELECT type FROM items WHERE id = ?1
             UNION ALL SELECT item_type FROM fill_aside WHERE subject = 'item' AND id = ?1 LIMIT 1",
        )?
        .query_row([id], |row| row.get(0))
        .optional()?)
}

#[cfg(test)]
mod tests {
    use super::super::restored::{
        held_bytes, held_item, hold_copy, release_compared, release_held_back, shown_floor,
    };
    use super::super::time::now_millis;
    use super::super::{clear_slice, meta_set, testing, upsert_edge, upsert_item};
    use super::*;

    const BEFORE: &str = "2026-03-01T00:00:00.000Z";
    const AFTER: &str = "2026-03-02T00:00:00.000Z";

    fn item(version: i64, title: &str, at: &str) -> WireItem {
        let mut item = testing::note("a", title, "body", "2026-01-01T00:00:00.000Z");
        item.version = version;
        item.updated_at = at.into();
        item
    }

    fn holds(conn: &Connection, item: &WireItem, tags: &[&str]) {
        let tags: Vec<String> = tags.iter().map(|tag| tag.to_string()).collect();
        upsert_item(conn, item, Some(&tags), &Default::default()).unwrap();
    }

    fn answered(conn: &Connection, subject: &str, id: &str, version: i64, print: Option<String>) {
        conn.execute(
            "INSERT INTO answer_receipts (write_id, subject, id, version, updated_at, removal,
                                          answered_at, seen, fingerprint, kind, base)
             VALUES (?2 || ' ' || ?3, ?1, ?2, ?3, ?4, 0, ?5 + ?3, 1, ?6, 'update_item', 'unproven')",
            params![subject, id, version, BEFORE, now_millis(), print],
        )
        .unwrap();
    }

    fn aside(conn: &Connection) -> Vec<String> {
        let mut held: Vec<_> = rows(conn).unwrap().into_iter().map(|row| row.1).collect();
        held.sort();
        held
    }

    #[test]
    fn a_restore_keeps_the_row_set_aside_but_for_a_later_one_of_this_device() {
        let mine = item(2, "mine", BEFORE);
        let (edit, archive) = (Some("update_item"), Some("transition_item"));
        let theirs = item(3, "theirs", AFTER);
        let older = item(1, "before", BEFORE);
        let later = item(3, "mine, later", AFTER);
        let tagged = item(2, "mine", AFTER);
        let untagged = item(2, "mine", "2026-02-01T00:00:00.000Z");
        for (brought, tags, own, expected) in [
            (&theirs, &[][..], None, ("mine", &["kept"][..])),
            (&older, &[], None, ("mine", &["kept"])),
            // An archive answers with the content the server holds.
            (&theirs, &[], archive, ("mine", &["kept"])),
            (&older, &[], archive, ("mine", &["kept"])),
            (&later, &["kept"], edit, ("mine, later", &["kept"])),
            (
                &tagged,
                &["also", "kept"],
                None,
                ("mine", &["also", "kept"]),
            ),
            (&untagged, &[], None, ("mine", &["kept"])),
        ] {
            let conn = testing::conn();
            holds(&conn, &mine, &["kept"]);
            answered(&conn, "item", "a", 2, mine.fingerprint());
            hold(&conn, None).unwrap();
            holds(&conn, brought, tags);
            if let Some(kind) = own {
                let print = brought.fingerprint();
                answered(&conn, "item", "a", brought.version, print);
                conn.execute(
                    "UPDATE answer_receipts SET kind = ?1, answered_at = answered_at + 9
                      WHERE version = ?2",
                    params![kind, brought.version],
                )
                .unwrap();
            }
            // A second fill adds to what the first set aside.
            hold(&conn, None).unwrap();
            clear_slice(&conn).unwrap();
            hold_copy(&conn).unwrap();
            assert!(aside(&conn).is_empty());
            let held = held_item(&conn, "a").unwrap().unwrap();
            assert_eq!(
                (held.properties["title"].as_str().unwrap(), &held.tags[..]),
                (
                    expected.0,
                    &expected
                        .1
                        .iter()
                        .map(|tag| tag.to_string())
                        .collect::<Vec<_>>()[..]
                ),
                "{brought:?}"
            );
        }
    }

    #[test]
    fn only_what_this_device_wrote_in_the_last_thirty_days_is_set_aside() {
        let conn = testing::conn();
        for id in ["a", "old", "theirs"] {
            let mut item = item(1, id, BEFORE);
            item.id = id.into();
            holds(&conn, &item, &[]);
        }
        upsert_edge(&conn, &testing::wire_edge("e", "theirs", "a", "references")).unwrap();
        answered(&conn, "item", "a", 1, None);
        answered(&conn, "edge", "e", 1, None);
        answered(&conn, "item", "old", 1, None);
        conn.execute(
            "UPDATE answer_receipts SET answered_at = ?1 WHERE id = 'old'",
            [shown_floor(&conn).unwrap() - 1],
        )
        .unwrap();
        hold(&conn, None).unwrap();
        release_compared(&conn).unwrap();
        assert_eq!(aside(&conn), ["a", "e"]);
        release_held_back(&conn).unwrap();
        assert!(aside(&conn).is_empty());

        meta_set(&conn, crate::folder::settings_file::META_FOLDER, "f").unwrap();
        hold(&conn, None).unwrap();
        assert!(aside(&conn).is_empty(), "a folder puts nothing back");
    }

    #[test]
    fn a_row_that_does_not_read_stops_no_fill() {
        let conn = testing::conn();
        holds(&conn, &item(1, "a", BEFORE), &[]);
        answered(&conn, "item", "a", 1, None);
        for id in ["e", "f"] {
            upsert_edge(&conn, &testing::wire_edge(id, "a", "a", "references")).unwrap();
            answered(&conn, "edge", id, 1, None);
        }
        conn.execute_batch(
            "UPDATE items SET properties = '{'; UPDATE edges SET properties = '{' WHERE id = 'f';",
        )
        .unwrap();
        hold(&conn, None).unwrap();
        assert_eq!(aside(&conn), ["e"]);
    }

    #[test]
    fn the_bytes_of_a_file_item_set_aside_are_kept_until_it_is_let_go() {
        let conn = testing::conn();
        let mut file = item(1, "a", BEFORE);
        file.properties
            .insert("blob_ref".into(), "sha256:mine".into());
        holds(&conn, &file, &[]);
        answered(&conn, "item", "a", 1, None);
        hold(&conn, None).unwrap();
        clear_slice(&conn).unwrap();
        assert_eq!(held_bytes(&conn).unwrap(), ["sha256:mine"]);
        release_held_back(&conn).unwrap();
        assert!(held_bytes(&conn).unwrap().is_empty());
    }
}
