//! `device/shown-rows-set-aside`. Compared with no restore found, another client's change of a row would read as a loss.

use std::collections::BTreeSet;

use rusqlite::{Connection, OptionalExtension, Params, ToSql, params, params_from_iter};
use serde_json::Value;

use super::{earlier, hold_outcomes, mark};
use crate::model::{QueuedWrite, WriteKind};
use crate::reach::Readable;
use crate::row_writes::{self, Op, RowText};
use crate::store::restored::{in_folder, kept, restore_held, shown_floor};
use crate::store::{self, Cached};
use crate::wire::RowsEvent;
use crate::{Result, tables};

/// No restore already found has set the row's table aside whole.
fn uncompared(row: &str) -> String {
    format!(
        "NOT EXISTS (SELECT 1 FROM held_tables h
                      WHERE h.item_id = {row}.item_id AND h.name = {row}.name AND h.restored = 1)"
    )
}

/// A kept answer names the row.
fn answered(row: &str, shown: usize) -> String {
    format!(
        "EXISTS (SELECT 1 FROM row_receipts c
                  WHERE c.item_id = {row}.item_id AND c.name = {row}.name AND c.id = {row}.id
                    AND {})",
        kept("c", shown)
    )
}

/// Before the copy's rows, or those of the table `only` names, are dropped.
pub(super) fn hold(conn: &Connection, only: Option<(&str, &str)>) -> Result<()> {
    // `folder-setup/restored-stops`: a folder puts nothing back.
    if in_folder(conn)? {
        return Ok(());
    }
    let named = match only {
        Some(_) => "AND c.item_id = ?2 AND c.name = ?3",
        None => "",
    };
    let shown = shown_floor(store::now_millis());
    let mut bound: Vec<&dyn ToSql> = vec![&shown];
    if let Some((item, table)) = &only {
        bound.extend([item as &dyn ToSql, table]);
    }
    // One statement: a table can hold as many answered rows as the cap allows.
    conn.prepare_cached(&format!(
        "INSERT OR IGNORE INTO aside_rows (item_id, name, id, body, withheld, updated_at)
         SELECT r.item_id, r.name, r.id, r.body, r.withheld, r.updated_at
           FROM (SELECT DISTINCT item_id, name, id FROM row_receipts c WHERE {} {named}) c
           CROSS JOIN table_rows r ON r.item_id = c.item_id AND r.name = c.name AND r.id = c.id
          WHERE {}
            AND NOT EXISTS (SELECT 1 FROM rows_laid l
                             WHERE l.item_id = r.item_id AND l.name = r.name AND l.id = r.id)
            AND NOT EXISTS (SELECT 1 FROM rows_beneath b
                             WHERE b.item_id = r.item_id AND b.name = r.name AND b.id = r.id)",
        kept("c", 1),
        uncompared("r")
    ))?
    .execute(&bound[..])?;
    let laid: Vec<(String, String, String)> = conn
        .prepare_cached(&format!(
            "SELECT item_id, name, id FROM (SELECT item_id, name, id FROM rows_laid
                                      UNION SELECT item_id, name, id FROM rows_beneath) {}",
            within(only)
        ))?
        .query_map(of(only), |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (item, table, id) in &laid {
        hold_beneath(conn, item, table, id)?;
    }
    stamp(conn, only)
}

/// Before `ids` of a table are replaced by a read of them.
pub(super) fn hold_replaced(
    conn: &Connection,
    item: &str,
    table: &str,
    ids: &[String],
) -> Result<()> {
    if in_folder(conn)? {
        return Ok(());
    }
    for id in ids {
        hold_beneath(conn, item, table, id)?;
    }
    stamp(conn, Some((item, table)))
}

fn hold_beneath(conn: &Connection, item: &str, table: &str, id: &str) -> Result<()> {
    if let Some((body, withheld, updated_at)) = row_writes::answered(conn, item, table, id)? {
        conn.prepare_cached(&format!(
            "INSERT OR IGNORE INTO aside_rows (item_id, name, id, body, withheld, updated_at)
             SELECT n.item_id, n.name, n.id, ?5, ?6, ?7
               FROM (SELECT ?2 AS item_id, ?3 AS name, ?4 AS id) n WHERE {} AND {}",
            answered("n", 1),
            uncompared("n")
        ))?
        .execute(params![
            shown_floor(store::now_millis()),
            item,
            table,
            id,
            body,
            withheld,
            updated_at
        ])?;
    }
    Ok(())
}

fn within(only: Option<(&str, &str)>) -> &'static str {
    match only {
        Some(_) => "WHERE item_id = ?1 AND name = ?2",
        None => "",
    }
}

fn of<'a>(only: Option<(&'a str, &'a str)>) -> impl Params + 'a {
    params_from_iter(only.into_iter().flat_map(|(item, table)| [item, table]))
}

/// Tells a stream opened before this that the rows were dropped since.
fn stamp(conn: &Connection, only: Option<(&str, &str)>) -> Result<()> {
    conn.prepare_cached(&format!(
        "INSERT INTO aside_tables (item_id, name, item_type, stamp)
         SELECT item_id, name, (SELECT type FROM items WHERE items.id = item_id), random()
           FROM aside_rows {} GROUP BY item_id, name
         ON CONFLICT (item_id, name) DO UPDATE SET
           item_type = coalesce(excluded.item_type, item_type), stamp = excluded.stamp",
        within(only)
    ))?
    .execute(of(only))?;
    Ok(())
}

/// A row set aside stays as this device's last answer left it. Where the copy holds no whole table that shows a write, the write's row is set aside with it.
pub(super) fn take_answer(
    conn: &Connection,
    write: &QueuedWrite,
    (item, table): (&str, &str),
    at: Option<&str>,
    results: &[Value],
) -> Result<()> {
    // Once a restore is found, `held_rows` holds what it lost, and the server answers from what it kept.
    if in_folder(conn)? || restore_held(conn)? {
        return Ok(());
    }
    // A table a hydration has yet to owe again has no state.
    let unshown = at.is_some()
        && !matches!(
            tables::state(conn, item, table)?.as_deref(),
            Some(tables::WHOLE | tables::ONLINE)
        );
    let lay = |id: &str, row: Option<RowText>| put(conn, item, table, id, row);
    if write.kind == WriteKind::UndoRows {
        for result in results {
            let Some(id) = result.get("id").and_then(Value::as_str) else {
                continue;
            };
            let takes = match aside(conn, item, table, id)? {
                Some(_) => undoes_last(conn, write, item, table, id)?,
                None => unshown,
            };
            if !takes {
                continue;
            }
            let outcome = result.get("outcome").and_then(Value::as_str);
            match (outcome, result.get("values")) {
                (Some("unchanged"), _) => {}
                (Some("created" | "replaced"), Some(Value::Object(values))) => {
                    let body = marfa_rules::number::object(values);
                    lay(id, Some((body, None, at.unwrap_or_default().to_string())))?;
                }
                _ => lay(id, None)?,
            }
        }
        return Ok(());
    }
    let ops = row_writes::queued_ops(&write.body)?;
    for id in ops.iter().map(Op::id).collect::<BTreeSet<_>>() {
        let held = aside(conn, item, table, id)?;
        if held.is_none() && !unshown {
            continue;
        }
        let patches = held.is_none()
            && matches!(ops.iter().rfind(|op| op.id() == id), Some(Op::Patch { .. }));
        let row = match row_writes::laid_on(held, &ops, id, at)? {
            None if patches => row_writes::answered(conn, item, table, id)?,
            row => row,
        };
        lay(id, row)?;
    }
    Ok(())
}

/// A server refuses to undo a batch another has since changed a row of, but one restored to before this device's last write gives back an older row.
fn undoes_last(
    conn: &Connection,
    undo: &QueuedWrite,
    item: &str,
    table: &str,
    id: &str,
) -> Result<bool> {
    let last: Option<String> = conn
        .query_row_cached(
            "SELECT batch FROM row_receipts
              WHERE item_id = ?1 AND name = ?2 AND id = ?3 AND write_id <> ?4
              ORDER BY ord DESC, answered_at DESC LIMIT 1",
            params![item, table, id, undo.id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(last.is_some() && last.as_deref() == undo.body.get("batch").and_then(Value::as_str))
}

fn aside(conn: &Connection, item: &str, table: &str, id: &str) -> Result<Option<RowText>> {
    Ok(conn
        .query_row_cached(
            "SELECT body, withheld, updated_at FROM aside_rows
              WHERE item_id = ?1 AND name = ?2 AND id = ?3",
            params![item, table, id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?)
}

fn put(conn: &Connection, item: &str, table: &str, id: &str, row: Option<RowText>) -> Result<()> {
    let Some((body, withheld, updated_at)) = row else {
        return let_go(conn, item, table, id);
    };
    conn.prepare_cached(
        "INSERT OR REPLACE INTO aside_rows (item_id, name, id, body, withheld, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?
    .execute(params![item, table, id, body, withheld, updated_at])?;
    conn.prepare_cached(
        "INSERT OR IGNORE INTO aside_tables (item_id, name, item_type, stamp)
         VALUES (?1, ?2, (SELECT type FROM items WHERE id = ?1), random())",
    )?
    .execute(params![item, table])?;
    Ok(())
}

pub(super) fn let_go(conn: &Connection, item: &str, table: &str, id: &str) -> Result<()> {
    conn.prepare_cached("DELETE FROM aside_rows WHERE item_id = ?1 AND name = ?2 AND id = ?3")?
        .execute(params![item, table, id])?;
    Ok(())
}

/// Another writer's change of a row the copy holds, or removal of any, came after what was set aside.
pub(super) fn let_go_changed(conn: &Connection, event: &RowsEvent) -> Result<()> {
    let (item, table) = (event.item.id.as_str(), event.table.as_str());
    let held = matches!(
        tables::state(conn, item, table)?.as_deref(),
        Some(tables::FILLING | tables::WHOLE)
    );
    for row in event.rows.iter().filter(|row| row.deleted || held) {
        if let Some((_, _, at)) = aside(conn, item, table, &row.id)?
            && !earlier(&event.last_activity_at, &at)
        {
            let_go(conn, item, table, &row.id)?;
        }
    }
    Ok(())
}

pub(crate) fn let_go_item(conn: &Connection, item: &str) -> Result<()> {
    for from in ["aside_rows", "aside_tables"] {
        conn.execute_cached(&format!("DELETE FROM {from} WHERE item_id = ?1"), [item])?;
    }
    Ok(())
}

/// Moves the rows to those compared, over any a page of the restored server can have brought, and marks every table a kept answer names, since a final patch or delete leaves no row.
pub(crate) fn promote(conn: &Connection) -> Result<()> {
    let shown = shown_floor(store::now_millis());
    let named: Vec<(String, String)> = conn
        .prepare(&format!(
            "SELECT DISTINCT r.item_id, r.name FROM row_receipts r
               LEFT JOIN item_tables t ON t.item_id = r.item_id AND t.name = r.name
              WHERE {} AND t.state IS NOT 'online'",
            kept("r", 1)
        ))?
        .query_map([shown], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (item, table) in named {
        if store::untaken_creates_for_item(conn, &item)?.is_empty() {
            mark(conn, &item, &table, true)?;
            hold_outcomes(conn, &item, &table, false)?;
        }
    }
    conn.execute(
        &format!(
            "INSERT OR REPLACE INTO held_rows (item_id, name, id, body, withheld, updated_at)
             SELECT a.item_id, a.name, a.id, a.body, a.withheld, a.updated_at
               FROM aside_rows a JOIN held_tables h ON h.item_id = a.item_id AND h.name = a.name
              WHERE h.restored = 1 AND {}",
            answered("a", 1)
        ),
        [shown],
    )?;
    forget(conn)
}

pub(crate) fn forget(conn: &Connection) -> Result<()> {
    conn.execute_batch("DELETE FROM aside_rows; DELETE FROM aside_tables;")?;
    Ok(())
}

pub(crate) fn types(conn: &Connection) -> Result<BTreeSet<String>> {
    Ok(conn
        .prepare("SELECT DISTINCT item_type FROM aside_tables WHERE item_type IS NOT NULL")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

/// Before a fill clears the copy, leaving out what `other_reach` does not read.
pub(crate) fn hold_for_fill(conn: &Connection, other_reach: Option<&Readable>) -> Result<()> {
    hold(conn, None)?;
    let Some(reach) = other_reach else {
        return Ok(());
    };
    for item_type in types(conn)? {
        if !reach.reads_type(&item_type) {
            conn.execute(
                "DELETE FROM aside_tables WHERE item_type = ?1",
                [&item_type],
            )?;
        }
    }
    let_go_unnamed(conn)
}

/// Lets go of each table the copy no longer holds, or reads online, and each row whose answers are no longer kept.
pub(super) fn let_go_unheld(conn: &Connection) -> Result<()> {
    conn.execute(
        "DELETE FROM aside_tables WHERE NOT EXISTS (
           SELECT 1 FROM item_tables t
            WHERE t.item_id = aside_tables.item_id AND t.name = aside_tables.name
              AND t.state <> 'online')",
        [],
    )?;
    let_go_unnamed(conn)
}

fn let_go_unnamed(conn: &Connection) -> Result<()> {
    conn.execute(
        &format!(
            "DELETE FROM aside_rows
              WHERE NOT EXISTS (SELECT 1 FROM aside_tables t
                                 WHERE t.item_id = aside_rows.item_id AND t.name = aside_rows.name)
                 OR NOT {}",
            answered("aside_rows", 1)
        ),
        [shown_floor(store::now_millis())],
    )?;
    conn.execute(
        "DELETE FROM aside_tables WHERE NOT EXISTS (
           SELECT 1 FROM aside_rows r
            WHERE r.item_id = aside_tables.item_id AND r.name = aside_tables.name)",
        [],
    )?;
    Ok(())
}

/// A table that was whole when a stream opened, with the stamp of its last drop.
pub(crate) type Whole = (String, String, i64);

pub(crate) fn whole(conn: &Connection) -> Result<Vec<Whole>> {
    Ok(conn
        .prepare_cached(
            "SELECT a.item_id, a.name, a.stamp FROM aside_tables a
               JOIN item_tables t ON t.item_id = a.item_id AND t.name = a.name
              WHERE t.state = 'whole'",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

/// `device/shown-rows-let-go`, for a stream that compared the copy's cursor with the log and reached the head with nothing lost: each table still whole, and not dropped and filled again since the stream opened, was read before any restore.
pub(crate) fn let_go_proven(conn: &Connection, opened: &[Whole]) -> Result<()> {
    for (item, table, stamp) in opened {
        conn.execute_cached(
            "DELETE FROM aside_tables
              WHERE item_id = ?1 AND name = ?2 AND stamp = ?3
                AND EXISTS (SELECT 1 FROM item_tables t
                             WHERE t.item_id = ?1 AND t.name = ?2 AND t.state = 'whole')",
            params![item, table, stamp],
        )?;
    }
    let_go_unheld(conn)
}
