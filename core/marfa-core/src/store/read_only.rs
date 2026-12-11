use super::meta::{META_READ_ONLY_READ, meta_get, meta_set};
use super::stamps::set_beneath;
use crate::error::CoreError;
use crate::model::{Item, Subject};
use rusqlite::{Connection, OptionalExtension, named_params, params};
use std::collections::HashMap;

pub(crate) fn mark_read_only_read(conn: &Connection) -> Result<(), CoreError> {
    let at = crate::clock::system_time()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    meta_set(conn, META_READ_ONLY_READ, &at.to_string())
}

/// Whether the copy has gone `every` or longer since its rows were held to the server's `read_only`. A time ahead of the clock says nothing of how
/// long it has been, so it owes one too.
pub(crate) fn read_only_owed(
    conn: &Connection,
    every: std::time::Duration,
) -> Result<bool, CoreError> {
    let at = meta_get(conn, META_READ_ONLY_READ)?
        .and_then(|at| at.parse().ok())
        .and_then(|at| std::time::UNIX_EPOCH.checked_add(std::time::Duration::from_secs(at)));
    let Some(at) = at else {
        return Ok(true);
    };
    Ok(crate::clock::system_time()
        .duration_since(at)
        .map_or(true, |since| since >= every))
}

/// Of each source and type, the row at `skip` of those that hold no mark and of those that do.
pub(crate) fn read_only_samples(
    conn: &Connection,
    skip: usize,
) -> Result<Vec<ReadOnlySample>, CoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT held.source, held.type,
                (SELECT id FROM items AS row
                  WHERE row.source = held.source AND row.type = held.type
                    AND row.version > 0 AND row.state <> 'trashed'
                    AND row.read_only_reason IS NULL
                    AND row.id NOT IN (SELECT id FROM beneath WHERE subject = 'item')
                  LIMIT 1 OFFSET ?1),
                (SELECT id FROM items AS row
                  WHERE row.source = held.source AND row.type = held.type
                    AND row.version > 0 AND row.state <> 'trashed'
                    AND row.read_only_reason IS NOT NULL
                    AND row.id NOT IN (SELECT id FROM beneath WHERE subject = 'item')
                  LIMIT 1 OFFSET ?1)
           FROM (SELECT DISTINCT source, type FROM items) AS held",
    )?;
    let groups = statement
        .query_map([skip as i64], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut samples = Vec::new();
    for (source, r#type, unmarked, marked) in groups {
        for (id, marked) in [(unmarked, false), (marked, true)] {
            if let Some(id) = id {
                samples.push(ReadOnlySample {
                    id,
                    source: source.clone(),
                    r#type: r#type.clone(),
                    marked,
                });
            }
        }
    }
    Ok(samples)
}

pub(crate) struct ReadOnlySample {
    pub(crate) id: String,
    pub(crate) source: String,
    pub(crate) r#type: String,
    pub(crate) marked: bool,
}

/// What a look learned of one source and type: `read_only` for a row that
/// holds no mark, and whether a row's own mark is in force.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ReadOnlyAnswer {
    pub(crate) read_only: Option<bool>,
    pub(crate) marks: Option<bool>,
}

impl ReadOnlyAnswer {
    fn shown(self, held: &Item) -> bool {
        let marked = held.read_only_reason.is_some() && self.marks.unwrap_or(held.read_only);
        let part = self
            .read_only
            .unwrap_or(held.read_only && held.read_only_reason.is_none());
        marked || part
    }
}

pub(crate) type ReadOnlyKnown = HashMap<(String, String), ReadOnlyAnswer>;

// A part the look did not learn is bound as NULL and kept as held.
macro_rules! part_held {
    () => {
        "coalesce(:read_only, read_only)"
    };
}
macro_rules! mark_held {
    () => {
        "CASE WHEN :marks IS NULL THEN read_only_marked
              ELSE (read_only_reason IS NOT NULL AND :marks) END"
    };
}
macro_rules! shown_moves {
    () => {
        concat!(
            "((read_only OR read_only_marked) IS NOT (",
            part_held!(),
            " OR ",
            mark_held!(),
            "))"
        )
    };
}

/// Which column of a source and type's rows a page holds to a look's answer, each read through its own index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReadOnlyPart {
    SourceAndType,
    Marks,
}

struct PageSql {
    last: &'static str,
    shown: &'static str,
    hold: &'static str,
}

// A part the answer leaves NULL matches no row.
macro_rules! page_sql {
    ($moving:literal) => {
        PageSql {
            last: concat!(
                "SELECT max(at) FROM (
                   SELECT rowid AS at FROM items
                    WHERE source = :source AND type = :type AND ",
                $moving,
                " AND rowid > :after ORDER BY rowid LIMIT :page)"
            ),
            shown: concat!(
                "SELECT count(*) FROM items
                  WHERE source = :source AND type = :type AND ",
                $moving,
                " AND rowid > :after AND rowid <= :last AND version > 0
                    AND id NOT IN (SELECT id FROM beneath WHERE subject = 'item') AND ",
                shown_moves!()
            ),
            hold: concat!(
                "UPDATE items SET read_only = ",
                part_held!(),
                ", read_only_marked = ",
                mark_held!(),
                " WHERE source = :source AND type = :type AND ",
                $moving,
                " AND rowid > :after AND rowid <= :last AND version > 0
                    AND id NOT IN (SELECT id FROM beneath WHERE subject = 'item')"
            ),
        }
    };
}

const SOURCE_AND_TYPE_PAGE: PageSql = page_sql!("read_only = NOT :read_only");
const MARKS_PAGE: PageSql =
    page_sql!("read_only_reason IS NOT NULL AND read_only_marked = NOT :marks");

/// Counts only the rows whose `read_only` as an app reads it moved.
pub(crate) fn hold_read_only_page(
    conn: &Connection,
    (source, r#type): (&str, &str),
    answer: ReadOnlyAnswer,
    part: ReadOnlyPart,
    after: i64,
    page: usize,
) -> Result<(u64, Option<i64>), CoreError> {
    let (sql, moving) = match part {
        ReadOnlyPart::SourceAndType => (SOURCE_AND_TYPE_PAGE, (":read_only", answer.read_only)),
        ReadOnlyPart::Marks => (MARKS_PAGE, (":marks", answer.marks)),
    };
    let last: Option<i64> = conn.prepare_cached(sql.last)?.query_row(
        &[
            (":source", &source as &dyn rusqlite::ToSql),
            (":type", &r#type),
            (":after", &after),
            (":page", &(page as i64)),
            (moving.0, &moving.1),
        ],
        |row| row.get(0),
    )?;
    let Some(last) = last else {
        return Ok((0, None));
    };
    let held = named_params! {
        ":source": source, ":type": r#type, ":after": after, ":last": last,
        ":read_only": answer.read_only, ":marks": answer.marks,
    };
    let shown: i64 = conn
        .prepare_cached(sql.shown)?
        .query_row(held, |row| row.get(0))?;
    conn.prepare_cached(sql.hold)?.execute(held)?;
    Ok((shown as u64, Some(last)))
}

/// Counts only the rows whose `read_only` as an app reads it moved.
pub(crate) fn hold_read_only_beneath(
    conn: &Connection,
    known: &ReadOnlyKnown,
    after: &str,
    page: usize,
) -> Result<(u64, Option<String>), CoreError> {
    let beneath: Vec<(String, String)> = conn
        .prepare_cached(
            "SELECT id, row FROM beneath WHERE subject = 'item' AND id > ?1
              ORDER BY id LIMIT ?2",
        )?
        .query_map(params![after, page as i64], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let last = beneath.last().map(|(id, _)| id.clone());
    let mut shown_moves = conn.prepare_cached(concat!(
        "SELECT ",
        shown_moves!(),
        " FROM items WHERE id = :id"
    ))?;
    let mut row = conn.prepare_cached(concat!(
        "UPDATE items SET read_only = ",
        part_held!(),
        ", read_only_marked = ",
        mark_held!(),
        " WHERE id = :id"
    ))?;
    let mut changed = 0;
    for (id, kept) in beneath {
        let Ok(mut held) = serde_json::from_str::<Item>(&kept) else {
            continue;
        };
        let Some(&answer) = known.get(&(held.source.clone(), held.r#type.clone())) else {
            continue;
        };
        let shown = answer.shown(&held);
        if held.read_only != shown {
            held.read_only = shown;
            set_beneath(conn, Subject::Item, &id, &serde_json::to_string(&held)?)?;
        }
        let parts = named_params! {
            ":id": id, ":read_only": answer.read_only, ":marks": answer.marks,
        };
        let moved: Option<bool> = shown_moves.query_row(parts, |row| row.get(0)).optional()?;
        row.execute(parts)?;
        changed += u64::from(moved == Some(true));
    }
    Ok((changed, last))
}
