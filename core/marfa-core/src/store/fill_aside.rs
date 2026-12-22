//! `device/shown-set-aside`: what this device's kept answers name, set aside while a fill replaces the copy. Nothing compares it until a restore is found.

use std::collections::BTreeSet;

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

use super::queue::{untaken_create_for_edge, untaken_creates_for_item};
use super::reads::{Unreadable, edge_by_id_with, edges_by_ids_with, items_by_ids_with};
use super::restored::{
    Receipt, before_fill, beneath_edges, beneath_items, edge_answer, in_folder, item_receipts,
    kept, shown_floor, subject_name, subject_named, unseen_receipts,
};
use super::stamps::{Stamp, beneath_edge, beneath_item};
use super::time::now_millis;
use crate::error::CoreError;
use crate::model::{Edge, Item, Subject};
use crate::reach::Readable;
use crate::wire::{EventPayload, WireEdge, WireItem};

/// Before a fill replaces the copy. Under another reach, only what that reach reads. A folder stops at a restore and puts nothing back.
pub(crate) fn hold(conn: &Connection, other_reach: Option<&Readable>) -> Result<(), CoreError> {
    if in_folder(conn)? {
        return Ok(());
    }
    before_fill(conn, &unseen_receipts(conn, i64::MAX)?)?;
    take_later(conn)?;
    if let Some(reach) = other_reach {
        let_go_unread(conn, reach)?;
    }
    let named = |table: &str, subject: Subject, wanted: &str| -> Result<Vec<String>, CoreError> {
        Ok(conn
            .prepare(&format!(
                "SELECT DISTINCT held.id FROM answer_receipts r JOIN {table} held ON held.id = r.id
                  WHERE r.subject = ?2 AND {} AND {wanted}
                    AND NOT EXISTS (SELECT 1 FROM fill_aside a WHERE a.subject = ?2 AND a.id = r.id)",
                kept("r", 1)
            ))?
            .query_map(
                params![shown_floor(now_millis()), subject_name(subject)],
                |row| row.get(0),
            )?
            .collect::<Result<_, _>>()?)
    };
    let reads = |item_type: Option<&str>, edge_type: Option<&str>| {
        other_reach.is_none_or(|reach| read_by(reach, item_type, edge_type))
    };
    // A row whose stored properties do not read is left out: refused, it would stop the fill that replaces it.
    let mut unreadable = Unreadable::Keep(Default::default());
    let items = named("items", Subject::Item, "held.type NOT LIKE 'system.%'")?;
    beneath_items(conn, &items, &mut unreadable, |item| {
        if reads(Some(&item.r#type), None) {
            put_item(conn, &item)?;
        }
        Ok(())
    })?;
    let named_edges = named("edges", Subject::Edge, "true")?;
    let mut edges = Vec::new();
    for edge in edges_by_ids_with(conn, &named_edges, &mut unreadable)? {
        let from_type = item_type(conn, &edge.from_id)?;
        if unreadable.why(&edge.id).is_none() && reads(from_type.as_deref(), Some(&edge.edge_type))
        {
            edges.push((edge.id, edge.from_id, edge.to_id));
        }
    }
    beneath_edges(conn, edges, |edge| put_edge(conn, &edge))
}

// An item type the copy did not hold is left to the comparison, which asks the server.
fn read_by(reach: &Readable, item_type: Option<&str>, edge_type: Option<&str>) -> bool {
    item_type.is_none_or(|held| reach.reads_type(held))
        && edge_type.is_none_or(|held| reach.reads_edge_type(held))
}

/// Moves what is set aside to what the next fill compares, now that a restore is found.
pub(crate) fn promote(conn: &Connection) -> Result<(), CoreError> {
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
    Ok(())
}

// What the copy holds now is taken where it is this device's later write, or the same content changed later in its state or tags. Any other row a part-filled copy holds may come from a restored server.
fn take_later(conn: &Connection) -> Result<(), CoreError> {
    for (subject, id, row) in rows(conn)? {
        match subject {
            Subject::Item => {
                let own = item_receipts(conn, &id)?.pop();
                if let Some(now) = copy_item(conn, &id)?
                    && At::item(&now).replaces(&At::item(&serde_json::from_str(&row)?), own)
                {
                    put_item(conn, &now)?;
                }
            }
            Subject::Edge => {
                let own = edge_answer(conn, &id)?;
                if let Some(now) = copy_edge(conn, &id)?
                    && At::edge(&now).replaces(&At::edge(&serde_json::from_str(&row)?), own)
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

    fn replaces(&self, aside: &At, own: Option<Receipt>) -> bool {
        let Some(print) = self.print.as_deref() else {
            return false;
        };
        if self.stamp.version == aside.stamp.version && self.print == aside.print {
            return self.stamp.later_than(&aside.stamp);
        }
        own.is_some_and(|own| own.answered() == Some((self.stamp.version, print)))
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

/// Keeps what is set aside at this device's latest write where the answer comes while the copy is not whole: the fill may never bring it, or bring another writer's version over it.
pub(super) fn take_answer(
    conn: &Connection,
    subject: Subject,
    id: &str,
    removal: bool,
    answered: Option<&Value>,
) -> Result<(), CoreError> {
    if in_folder(conn)? || super::hydrated(conn)? {
        return Ok(());
    }
    let row = answered.and_then(|answered| answered.get(subject_name(subject)));
    match (subject, row) {
        (Subject::Item, Some(row)) => {
            let tags = match aside_item(conn, id)? {
                Some(aside) => aside.tags,
                None => copy_item(conn, id)?.map_or(Vec::new(), |held| held.tags),
            };
            let item = serde_json::from_value::<WireItem>(row.clone())
                .map_err(CoreError::from)
                .and_then(|item| Item::from_wire(item, tags));
            match item {
                Ok(item) if !item.r#type.starts_with("system.") => put_item(conn, &item),
                _ => Ok(()),
            }
        }
        (Subject::Edge, Some(row)) => match serde_json::from_value::<WireEdge>(row.clone()) {
            Ok(edge) => put_edge(conn, &Edge::from(edge)),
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

/// An `item.purged` or `edge.deleted` a fill's replay takes.
pub(crate) fn let_go_removed(conn: &Connection, payload: &EventPayload) -> Result<(), CoreError> {
    match (&payload.item, &payload.edge) {
        (Some(item), _) => let_go(conn, Subject::Item, &item.id),
        (None, Some(edge)) => let_go(conn, Subject::Edge, &edge.id),
        (None, None) => Ok(()),
    }
}

/// The item types and edge types of what is set aside.
pub(super) fn types(conn: &Connection) -> Result<(BTreeSet<String>, BTreeSet<String>), CoreError> {
    let mut types = (BTreeSet::new(), BTreeSet::new());
    for (item_type, edge_type) in type_pairs(conn)? {
        types.0.extend(item_type);
        types.1.extend(edge_type);
    }
    Ok(types)
}

fn type_pairs(conn: &Connection) -> Result<Vec<(Option<String>, Option<String>)>, CoreError> {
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

fn aside_item(conn: &Connection, id: &str) -> Result<Option<Item>, CoreError> {
    let row: Option<String> = conn
        .prepare_cached("SELECT row FROM fill_aside WHERE subject = 'item' AND id = ?1")?
        .query_row([id], |row| row.get(0))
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
        held_bytes, held_item, hold_copy, release_compared, release_held_back,
    };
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
        let theirs = item(3, "theirs", AFTER);
        let older = item(1, "before", BEFORE);
        let later = item(3, "mine, later", AFTER);
        let tagged = item(2, "mine", AFTER);
        let untagged = item(2, "mine", "2026-02-01T00:00:00.000Z");
        for (brought, tags, own, expected) in [
            (&theirs, &[][..], false, ("mine", &["kept"][..])),
            (&older, &[], false, ("mine", &["kept"])),
            (&later, &["kept"], true, ("mine, later", &["kept"])),
            (
                &tagged,
                &["also", "kept"],
                false,
                ("mine", &["also", "kept"]),
            ),
            (&untagged, &[], false, ("mine", &["kept"])),
        ] {
            let conn = testing::conn();
            holds(&conn, &mine, &["kept"]);
            answered(&conn, "item", "a", 2, mine.fingerprint());
            hold(&conn, None).unwrap();
            holds(&conn, brought, tags);
            if own {
                answered(&conn, "item", "a", 3, brought.fingerprint());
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
            [shown_floor(now_millis()) - 1],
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
