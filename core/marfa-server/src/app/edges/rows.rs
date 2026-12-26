use std::collections::HashMap;

use marfa_rules::catalog;
use marfa_rules::edges::{Graph, Link, OnDelete};
use rusqlite::functions::FunctionFlags;
use rusqlite::{OptionalExtension, Row, Transaction, params, params_from_iter};

use super::{Edge, placement_names};
use crate::app::answers;
use crate::app::blobs::references;
use crate::app::catalog::Catalog;
use crate::app::query::{Reach, Sql};
use crate::app::refusal::{Refusal, Result};
use marfa_rules::fingerprint::{self, Digest};

const EDGE: &str = "SELECT seq, id, from_id, to_id, edge_type, json(properties), version, \
     created_at, updated_at, fingerprint FROM edges";

fn edge_of(row: &Row<'_>) -> rusqlite::Result<Edge> {
    Ok(Edge {
        seq: row.get(0)?,
        id: row.get(1)?,
        from_id: row.get(2)?,
        to_id: row.get(3)?,
        edge_type: row.get(4)?,
        properties: row.get(5)?,
        version: row.get(6)?,
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
        fingerprint: row.get(9)?,
    })
}

pub(super) fn content_digest(
    edge_type: &str,
    from_id: &str,
    to_id: &str,
    properties: &str,
) -> Result<Digest> {
    let properties = serde_json::from_str(properties)
        .map_err(|_| Refusal::internal("an edge's properties do not read"))?;
    Ok(fingerprint::edge(edge_type, from_id, to_id, properties))
}

// Gives each unfilled edge after `after` its fingerprint, and answers the last position it
// walked, or `None` once nothing is left.
pub(crate) fn fill_fingerprints(
    tx: &Transaction<'_>,
    after: i64,
    limit: i64,
) -> Result<Option<i64>> {
    let mut last = None;
    let mut filled = Vec::new();
    let mut statement = tx.prepare_cached(
        "SELECT seq, fingerprint IS NULL, edge_type, from_id, to_id, \
         CASE WHEN json_valid(properties, 8) THEN json(properties) END \
         FROM edges WHERE seq > ?1 ORDER BY seq LIMIT ?2",
    )?;
    let mut found = statement.query(params![after, limit])?;
    while let Some(row) = found.next()? {
        let at: i64 = row.get(0)?;
        last = Some(at);
        if !row.get::<_, bool>(1)? {
            continue;
        }
        let properties: Option<String> = row.get(5)?;
        let digest = properties
            .ok_or_else(|| Refusal::internal("an edge's properties do not read"))
            .and_then(|properties| {
                content_digest(
                    &row.get::<_, String>(2)?,
                    &row.get::<_, String>(3)?,
                    &row.get::<_, String>(4)?,
                    &properties,
                )
            });
        match digest {
            Ok(digest) => filled.push((at, digest)),
            Err(refusal) => tracing::warn!(
                code = refusal.code.wire(),
                "A stored edge does not read, so its fingerprint stays unfilled"
            ),
        }
    }
    let mut update = tx.prepare_cached("UPDATE edges SET fingerprint = ?2 WHERE seq = ?1")?;
    for (at, digest) in filled {
        update.execute(params![at, digest.as_slice()])?;
    }
    Ok(last)
}

pub(super) fn by_id(tx: &Transaction<'_>, id: &str) -> Result<Option<Edge>> {
    let mut statement = tx.prepare_cached(&format!("{EDGE} WHERE id = ?1"))?;
    Ok(statement.query_row([id], edge_of).optional()?)
}

pub(super) fn by_triple(
    tx: &Transaction<'_>,
    source: &str,
    target: &str,
    edge_type: &str,
) -> Result<Option<Edge>> {
    let mut statement = tx.prepare_cached(&format!(
        "{EDGE} WHERE from_id = ?1 AND to_id = ?2 AND edge_type = ?3"
    ))?;
    Ok(statement
        .query_row([source, target, edge_type], edge_of)
        .optional()?)
}

pub(super) fn leaving(tx: &Transaction<'_>, id: &str, edge_type: &str) -> Result<Vec<Edge>> {
    let mut statement = tx.prepare_cached(&format!(
        "{EDGE} WHERE from_id = ?1 AND edge_type = ?2 ORDER BY created_at, id"
    ))?;
    let found = statement.query_map([id, edge_type], edge_of)?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn arriving(tx: &Transaction<'_>, id: &str, edge_type: &str) -> Result<Vec<Edge>> {
    let mut statement = tx.prepare_cached(&format!(
        "{EDGE} WHERE to_id = ?1 AND edge_type = ?2 ORDER BY created_at, id"
    ))?;
    let found = statement.query_map([id, edge_type], edge_of)?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn touching(tx: &Transaction<'_>, id: &str) -> Result<Vec<Edge>> {
    let mut statement = tx.prepare_cached(&format!(
        "{EDGE} WHERE from_id = ?1 UNION ALL {EDGE} WHERE to_id = ?1 AND from_id <> ?1"
    ))?;
    let found = statement.query_map([id], edge_of)?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

pub(super) struct NewEdge<'a> {
    pub id: &'a str,
    pub from_id: &'a str,
    pub to_id: &'a str,
    pub edge_type: &'a str,
    pub properties: &'a str,
    pub at: &'a str,
}

impl NewEdge<'_> {
    fn digest(&self) -> Result<Digest> {
        content_digest(self.edge_type, self.from_id, self.to_id, self.properties)
    }
}

pub(super) fn insert(tx: &Transaction<'_>, edge: &NewEdge<'_>) -> Result<Edge> {
    tx.prepare_cached(
        "INSERT INTO edges (id, from_id, to_id, edge_type, properties, version, \
         created_at, updated_at, fingerprint) VALUES (?1, ?2, ?3, ?4, jsonb(?5), 1, ?6, ?6, ?7)",
    )?
    .execute(params![
        edge.id,
        edge.from_id,
        edge.to_id,
        edge.edge_type,
        edge.properties,
        edge.at,
        edge.digest()?.as_slice()
    ])?;
    written(tx, edge.id)
}

pub(super) fn insert_restored(
    tx: &Transaction<'_>,
    edge: &NewEdge<'_>,
    version: i64,
    updated_at: &str,
) -> Result<Edge> {
    tx.prepare_cached(
        "INSERT INTO edges (id, from_id, to_id, edge_type, properties, version, \
         created_at, updated_at, fingerprint) VALUES (?1, ?2, ?3, ?4, jsonb(?5), ?6, ?7, ?8, ?9)",
    )?
    .execute(params![
        edge.id,
        edge.from_id,
        edge.to_id,
        edge.edge_type,
        edge.properties,
        version,
        edge.at,
        updated_at,
        edge.digest()?.as_slice()
    ])?;
    written(tx, edge.id)
}

pub(super) struct Landed<'a> {
    pub from_id: &'a str,
    pub to_id: &'a str,
    pub properties: &'a str,
    pub at: &'a str,
}

pub(super) fn advance(tx: &Transaction<'_>, edge: &Edge, next: &Landed<'_>) -> Result<Edge> {
    tx.prepare_cached(
        "UPDATE edges SET from_id = ?2, to_id = ?3, properties = jsonb(?4), \
         version = version + 1, updated_at = ?5, fingerprint = ?6 WHERE seq = ?1",
    )?
    .execute(params![
        edge.seq,
        next.from_id,
        next.to_id,
        next.properties,
        next.at,
        content_digest(&edge.edge_type, next.from_id, next.to_id, next.properties)?.as_slice()
    ])?;
    written(tx, &edge.id)
}

pub(super) fn delete(tx: &Transaction<'_>, edge: &Edge) -> Result<()> {
    references::forget(tx, references::Row::Edge(edge.seq))?;
    tx.prepare_cached("DELETE FROM edges WHERE seq = ?1")?
        .execute([edge.seq])?;
    Ok(())
}

// Every insert and update of an edge ends here, so a placement's names follow its path.
fn written(tx: &Transaction<'_>, id: &str) -> Result<Edge> {
    let edge = by_id(tx, id)?.ok_or_else(|| Refusal::internal("a written edge is gone"))?;
    if edge.edge_type == "in-folder" {
        placement_names::keep(tx, edge.seq)?;
    }
    Ok(edge)
}

pub(super) fn count_of_type(tx: &Transaction<'_>, edge_type: &str) -> Result<i64> {
    Ok(tx
        .prepare_cached("SELECT COUNT(*) FROM edges WHERE edge_type = ?1")?
        .query_row([edge_type], |row| row.get(0))?)
}

pub(super) fn holds_type_under(
    tx: &Transaction<'_>,
    prefix: &str,
    wanted: impl Fn(&str) -> bool,
) -> Result<bool> {
    let upper = format!("{prefix}/");
    let mut after = format!("{prefix}.");
    let mut statement = tx.prepare_cached(
        "SELECT MIN(edge_type) FROM edges WHERE edge_type > ?1 AND edge_type < ?2",
    )?;
    while let Some(next) =
        statement.query_row([&after, &upper], |row| row.get::<_, Option<String>>(0))?
    {
        if wanted(&next) {
            return Ok(true);
        }
        after = next;
    }
    Ok(false)
}

pub(super) fn types_at(
    tx: &Transaction<'_>,
    edge_type: &str,
    end: catalog::End,
) -> Result<Vec<String>> {
    let column = match end {
        catalog::End::From => "from_id",
        catalog::End::To => "to_id",
    };
    let mut statement = tx.prepare(&format!(
        "SELECT DISTINCT i.type FROM edges e JOIN items i ON i.id = e.{column} \
         WHERE e.edge_type = ?1 ORDER BY i.type"
    ))?;
    let found = statement.query_map([edge_type], |row| row.get(0))?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn kinds_at(
    tx: &Transaction<'_>,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<Vec<String>> {
    let (column, id) = match (from, to) {
        (Some(id), _) => ("from_id", id),
        (None, Some(id)) => ("to_id", id),
        (None, None) => return Ok(Vec::new()),
    };
    let mut statement = tx.prepare_cached(&format!(
        "SELECT DISTINCT edge_type FROM edges WHERE {column} = ?1 ORDER BY edge_type"
    ))?;
    let found = statement.query_map([id], |row| row.get(0))?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

/// Untidy paths need component-wise counting to match the device.
const UNTIDY: &str = "instr('/' || p || '/', '//') > 0 OR instr('/' || p || '/', '/./') > 0";

pub(super) struct Tally {
    pub name: Option<String>,
    pub direct: i64,
    pub deeper: i64,
}

pub(super) struct Placed {
    pub tallies: Vec<Tally>,
    pub tidy: i64,
    pub untidy: Vec<String>,
    pub unreadable: i64,
}

const ACCEPTED: &str = "marfa_accepted_folder_path";

fn serve_accepted(tx: &Transaction<'_>) -> Result<()> {
    tx.create_scalar_function(
        ACCEPTED,
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |context| {
            let path: Option<String> = context.get(0)?;
            Ok(path.is_some_and(|path| super::write::folder_path_accepted(&path)))
        },
    )?;
    Ok(())
}

/// A nonempty prefix ends in `/` so it matches a complete directory name.
pub(super) fn placed(
    tx: &Transaction<'_>,
    folder: &str,
    prefix: &str,
    from: Option<&Reach>,
) -> Result<Placed> {
    serve_accepted(tx)?;
    let mut sql = Sql::new(&format!(
        "WITH placed(p, ok, u) AS MATERIALIZED (SELECT p, ok, ok AND ({UNTIDY}) FROM \
         (SELECT p, {ACCEPTED}(p) AS ok FROM (SELECT CASE WHEN json_type(e.properties, '$.path') = 'text' \
         THEN json_extract(e.properties, '$.path') END AS p \
         FROM edges e JOIN items f ON f.id = e.from_id WHERE e.to_id = "
    ));
    sql.bind(folder.to_string());
    sql.push(" AND e.edge_type = 'in-folder' AND f.state <> 'trashed'");
    if let Some(reach) = from {
        sql.push(" AND ");
        reach.clause(&mut sql, "f", false);
    }
    let kept = prefix.chars().count();
    sql.push(&format!(
        "))), cut AS (SELECT r, instr(r, '/') AS s, length(r) - length(replace(r, '/', '')) AS k \
         FROM (SELECT substr(p, {}) AS r FROM placed WHERE ok AND NOT u",
        kept + 1
    ));
    if !prefix.is_empty() {
        sql.push(&format!(" AND substr(p, 1, {kept}) = "));
        sql.bind(prefix.to_string());
    }
    sql.push(
        ")) SELECT 0, CASE WHEN s > 0 THEN substr(r, 1, s - 1) END, \
         SUM(k = 1), SUM(k > 1), SUM(k = 0) FROM cut \
         GROUP BY 2 \
         UNION ALL SELECT 1, NULL, COUNT(*), 0, 0 FROM placed WHERE ok AND NOT u \
         UNION ALL SELECT 2, p, 0, 0, 0 FROM placed WHERE u \
         UNION ALL SELECT 3, NULL, COUNT(*), 0, 0 FROM placed WHERE NOT ok",
    );
    let mut statement = tx.prepare_cached(&sql.text)?;
    let mut found = statement.query(params_from_iter(&sql.values))?;
    let mut placed = Placed {
        tallies: Vec::new(),
        tidy: 0,
        untidy: Vec::new(),
        unreadable: 0,
    };
    while let Some(row) = found.next()? {
        match row.get::<_, i64>(0)? {
            0 => {
                let name: Option<String> = row.get(1)?;
                let direct = match name {
                    Some(_) => row.get(2)?,
                    None => row.get(4)?,
                };
                placed.tallies.push(Tally {
                    deeper: row.get(3)?,
                    name,
                    direct,
                });
            }
            1 => placed.tidy = row.get(2)?,
            3 => placed.unreadable = row.get(2)?,
            _ => placed.untidy.push(row.get(1)?),
        }
    }
    Ok(placed)
}

pub(super) type Position = (String, String);

#[derive(Clone, Copy)]
pub(super) struct Page<'a> {
    pub from: Option<&'a str>,
    pub to: Option<&'a str>,
    pub edge_types: &'a [String],
    pub catalog_types: &'a [String],
    pub updated_after: Option<&'a str>,
    pub updated_before: Option<&'a str>,
    pub after: Option<&'a Position>,
    pub by_change: bool,
    pub limit: i64,
}

const EDGE_FROM: &str = "SELECT e.seq, e.id, e.from_id, e.to_id, e.edge_type, json(e.properties), \
     e.version, e.created_at, e.updated_at, e.fingerprint FROM edges e \
     JOIN items f ON f.id = e.from_id";

/// The fewest edges a narrowed page walks in order before it asks the other indexes.
const WINDOW: i64 = 1_000;

/// A page of an answer that already holds `held` bytes. Each edge is judged before it is counted.
pub(super) fn page(
    tx: &Transaction<'_>,
    page: &Page<'_>,
    from: Option<&Reach>,
    keeps: impl Fn(&str) -> bool,
    held: usize,
) -> Result<answers::Page<Edge>> {
    let mut kept = answers::Page::beside(held, page.limit);
    let listed: Vec<String>;
    let widened: Page<'_>;
    let page = if page.catalog_types.is_empty() {
        page
    } else {
        listed = with_orphans(tx, page.edge_types, page.catalog_types, &keeps)?;
        if listed.is_empty() {
            return Ok(kept);
        }
        widened = Page {
            edge_types: &listed,
            catalog_types: &[],
            ..*page
        };
        &widened
    };
    if let Some(window) = window_of(page, from) {
        let walked = walk_window(tx, page, from, window, &keeps, &mut kept)?;
        if kept.more || walked < window {
            return Ok(kept);
        }
        kept = answers::Page::beside(held, page.limit);
    }
    let sql = page_sql(page, from);
    let mut statement = tx.prepare_cached(&sql.text)?;
    let mut found = statement.query(params_from_iter(&sql.values))?;
    while let Some(row) = found.next()? {
        let edge = edge_of(row)?;
        if keeps(&edge.edge_type) {
            if kept.is_full() {
                break;
            }
            keep(&mut kept, edge);
        }
    }
    Ok(kept)
}

fn keep(page: &mut answers::Page<Edge>, edge: Edge) {
    let bytes = edge.properties.len();
    page.push(edge, bytes);
}

fn with_orphans(
    tx: &Transaction<'_>,
    listed: &[String],
    catalog: &[String],
    keeps: impl Fn(&str) -> bool,
) -> Result<Vec<String>> {
    let mut statement = tx.prepare_cached(
        "WITH RECURSIVE stored(edge_type) AS (SELECT MIN(edge_type) FROM edges \
         UNION ALL SELECT (SELECT MIN(e.edge_type) FROM edges e \
         WHERE e.edge_type > stored.edge_type) FROM stored WHERE stored.edge_type IS NOT NULL) \
         SELECT edge_type FROM stored WHERE edge_type IS NOT NULL",
    )?;
    let stored = statement.query_map([], |row| row.get::<_, String>(0))?;
    let mut kinds = listed.to_vec();
    for edge_type in stored {
        let edge_type = edge_type?;
        if !catalog.contains(&edge_type) && !kinds.contains(&edge_type) && keeps(&edge_type) {
            kinds.push(edge_type);
        }
    }
    kinds.sort();
    Ok(kinds)
}

/// The order index fills a dense page at once but a sparse one only by walking the table.
fn window_of(page: &Page<'_>, from: Option<&Reach>) -> Option<i64> {
    let ordered_by_type = page.edge_types.len() == 1 && !page.by_change;
    let narrowed = from.is_some() || !page.edge_types.is_empty();
    (narrowed && !held_to_an_item(page) && !(from.is_none() && ordered_by_type))
        .then(|| (page.limit * 10).max(WINDOW))
}

/// A page of one item's edges reads them through that item's index, whatever the caller reads.
fn held_to_an_item(page: &Page<'_>) -> bool {
    page.from.is_some() || page.to.is_some()
}

fn order_of(page: &Page<'_>) -> (&'static str, &'static str, &'static str) {
    if page.by_change {
        ("updated_at", ">", "ASC")
    } else {
        ("created_at", "<", "DESC")
    }
}

fn bounds(sql: &mut Sql, page: &Page<'_>) {
    if let Some(from) = page.from {
        sql.push(" AND e.from_id = ");
        sql.bind(from.to_string());
    }
    if let Some(to) = page.to {
        sql.push(" AND e.to_id = ");
        sql.bind(to.to_string());
    }
    if let Some(after) = page.updated_after {
        sql.push(" AND e.updated_at >= ");
        sql.bind(after.to_string());
    }
    if let Some(before) = page.updated_before {
        sql.push(" AND e.updated_at < ");
        sql.bind(before.to_string());
    }
    let (column, sense, _) = order_of(page);
    if let Some((at, id)) = page.after {
        sql.push(&format!(" AND (e.{column}, e.id) {sense} ("));
        sql.bind(at.clone());
        sql.push(", ");
        sql.bind(id.clone());
        sql.push(")");
    }
}

/// What the caller reads of the page; each `unindexed` keeps the planner off that index.
fn readable(
    sql: &mut Sql,
    page: &Page<'_>,
    from: Option<&Reach>,
    (types_unindexed, reach_unindexed): (bool, bool),
) {
    if !page.edge_types.is_empty() {
        sql.push(if types_unindexed {
            " AND +e.edge_type IN ("
        } else {
            " AND e.edge_type IN ("
        });
        sql.list(page.edge_types);
        sql.push(")");
    }
    if let Some(reach) = from {
        sql.push(" AND ");
        reach.clause(sql, "f", reach_unindexed);
    }
}

pub(super) fn tally(
    tx: &Transaction<'_>,
    edge_types: &[String],
    from: Option<&Reach>,
) -> Result<HashMap<String, i64>> {
    let sql = tally_sql(tx, edge_types, from)?;
    let mut statement = tx.prepare_cached(&sql.text)?;
    let found = statement.query_map(params_from_iter(&sql.values), |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

fn tally_sql(tx: &Transaction<'_>, edge_types: &[String], from: Option<&Reach>) -> Result<Sql> {
    let every = Page {
        from: None,
        to: None,
        edge_types,
        catalog_types: &[],
        updated_after: None,
        updated_before: None,
        after: None,
        by_change: false,
        limit: 0,
    };
    // CROSS JOIN holds the side named first outermost, whatever the planner would guess.
    let (tables, unindexed) = match from {
        None => ("edges e", (false, false)),
        Some(reach) if fewer_edges(tx, edge_types, reach)? => (
            "edges e CROSS JOIN items f ON f.id = e.from_id",
            (false, true),
        ),
        Some(_) => (
            "items f CROSS JOIN edges e ON e.from_id = f.id",
            (true, false),
        ),
    };
    let mut sql = Sql::new(&format!(
        "SELECT e.edge_type, COUNT(*) FROM {tables} WHERE 1 = 1"
    ));
    readable(&mut sql, &every, from, unindexed);
    sql.push(" GROUP BY e.edge_type");
    Ok(sql)
}

/// An edge walked costs a read of the edge and one of its item, several times an item walked.
const ITEMS_PER_EDGE: i64 = 4;

/// Bounds what deciding adds to a count that walks the items.
const MOST_EDGES_WALKED: i64 = 10_000;

fn fewer_edges(tx: &Transaction<'_>, edge_types: &[String], reach: &Reach) -> Result<bool> {
    let count = |sql: Sql| -> Result<i64> {
        Ok(tx
            .prepare_cached(&sql.text)?
            .query_row(params_from_iter(&sql.values), |row| row.get(0))?)
    };
    // The highest `seq` is at least the number of items.
    let items = count(Sql::new("SELECT IFNULL(MAX(seq), 0) FROM items"))?;
    let most = (items / ITEMS_PER_EDGE).min(MOST_EDGES_WALKED);
    let mut sql = Sql::new("SELECT COUNT(*) FROM (SELECT 1 FROM edges WHERE edge_type IN (");
    sql.list(edge_types);
    sql.push(") LIMIT ");
    sql.bind(most + 1);
    sql.push(")");
    let edges = count(sql)?;
    if edges > most {
        return Ok(false);
    }
    let needed = edges * ITEMS_PER_EDGE;
    let mut sql = Sql::new("SELECT COUNT(*) FROM (SELECT 1 FROM items f WHERE ");
    reach.walked(&mut sql, "f");
    sql.push(" LIMIT ");
    sql.bind(needed);
    sql.push(")");
    Ok(count(sql)? >= needed)
}

fn ordered(sql: &mut Sql, page: &Page<'_>) {
    let (column, _, order) = order_of(page);
    sql.push(&format!(" ORDER BY e.{column} {order}, e.id {order}"));
}

fn page_sql(page: &Page<'_>, from: Option<&Reach>) -> Sql {
    let mut sql = Sql::new(&format!("{EDGE_FROM} WHERE 1 = 1"));
    bounds(&mut sql, page);
    readable(&mut sql, page, from, (false, held_to_an_item(page)));
    ordered(&mut sql, page);
    sql
}

fn window_sql(page: &Page<'_>, from: Option<&Reach>, window: i64) -> Sql {
    let mut sql = Sql::new(
        "SELECT e.seq, e.id, e.from_id, e.to_id, e.edge_type, \
         CASE WHEN (1 = 1",
    );
    readable(&mut sql, page, from, (true, true));
    sql.push(
        ") THEN (SELECT json(held.properties) FROM edges held WHERE held.seq = e.seq) END, \
         e.version, e.created_at, e.updated_at, e.fingerprint FROM (SELECT e.seq, e.id, \
         e.from_id, e.to_id, e.edge_type, e.version, e.created_at, e.updated_at, e.fingerprint \
         FROM edges e WHERE 1 = 1",
    );
    bounds(&mut sql, page);
    ordered(&mut sql, page);
    sql.push(" LIMIT ");
    sql.bind(window);
    sql.push(") e JOIN items f ON f.id = e.from_id");
    ordered(&mut sql, page);
    sql
}

fn walk_window(
    tx: &Transaction<'_>,
    page: &Page<'_>,
    from: Option<&Reach>,
    window: i64,
    keeps: impl Fn(&str) -> bool,
    kept: &mut answers::Page<Edge>,
) -> Result<i64> {
    let sql = window_sql(page, from, window);
    let mut statement = tx.prepare_cached(&sql.text)?;
    let mut found = statement.query(params_from_iter(&sql.values))?;
    let mut walked = 0;
    while let Some(row) = found.next()? {
        walked += 1;
        if row.get_ref(5)?.data_type() == rusqlite::types::Type::Null {
            continue;
        }
        let edge = edge_of(row)?;
        if keeps(&edge.edge_type) {
            if kept.is_full() {
                break;
            }
            keep(kept, edge);
        }
    }
    Ok(walked)
}

#[cfg(test)]
fn page_statements(page: &Page<'_>, from: Option<&Reach>) -> Vec<Sql> {
    let mut statements = vec![page_sql(page, from)];
    if let Some(window) = window_of(page, from) {
        statements.push(window_sql(page, from, window));
    }
    statements
}

pub(super) fn hosts_out_of_bin(
    tx: &Transaction<'_>,
    id: &str,
) -> Result<Vec<(String, String, String)>> {
    let mut statement = tx.prepare_cached(
        "SELECT e.edge_type, h.type, json(h.properties) FROM edges e \
         JOIN items h ON h.id = e.to_id \
         WHERE e.from_id = ?1 AND h.state <> 'trashed' \
         ORDER BY e.created_at, e.id",
    )?;
    let found = statement.query_map([id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

pub(crate) struct Store<'a, 'c> {
    pub tx: &'a Transaction<'c>,
    pub catalog: &'a Catalog,
}

fn links(tx: &Transaction<'_>, column: &str, id: &str) -> Result<Vec<Link>> {
    let mut statement = tx.prepare_cached(&format!(
        "SELECT id, edge_type, from_id, to_id FROM edges WHERE {column} = ?1"
    ))?;
    let found = statement.query_map([id], |row| {
        Ok(Link {
            id: row.get(0)?,
            edge_type: row.get(1)?,
            from: row.get(2)?,
            to: row.get(3)?,
        })
    })?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

impl Graph for Store<'_, '_> {
    type Error = Refusal;

    fn outbound(&self, id: &str) -> Result<Vec<Link>> {
        links(self.tx, "from_id", id)
    }

    fn inbound(&self, id: &str) -> Result<Vec<Link>> {
        links(self.tx, "to_id", id)
    }

    fn triple(
        &self,
        source: &str,
        target: &str,
        edge_type: &str,
        except: Option<&str>,
    ) -> Result<Option<String>> {
        Ok(self
            .tx
            .prepare_cached(
                "SELECT id FROM edges
                  WHERE from_id = ?1 AND to_id = ?2 AND edge_type = ?3
                    AND (?4 IS NULL OR id <> ?4)",
            )?
            .query_row(params![source, target, edge_type, except], |row| row.get(0))
            .optional()?)
    }

    fn in_bin(&self, id: &str) -> Result<bool> {
        Ok(self
            .tx
            .prepare_cached("SELECT state = 'trashed' FROM items WHERE id = ?1")?
            .query_row([id], |row| row.get(0))
            .optional()?
            .unwrap_or(false))
    }

    fn holds(&self, id: &str) -> Result<bool> {
        Ok(self
            .tx
            .prepare_cached("SELECT 1 FROM items WHERE id = ?1")?
            .query_row([id], |_| Ok(()))
            .optional()?
            .is_some())
    }

    fn on_delete(&self, edge_type: &str) -> OnDelete {
        OnDelete::of(
            self.catalog
                .edge_kind(edge_type)
                .map(|kind| kind.cascade_on_delete.as_str()),
        )
    }
}

#[derive(Clone, Debug)]
pub struct End {
    pub seq: i64,
    pub type_id: String,
    pub state: String,
}

pub(super) fn with_ends(
    tx: &Transaction<'_>,
    after: i64,
    limit: i64,
) -> Result<Vec<(Edge, End, End)>> {
    let mut statement = tx.prepare_cached(
        "SELECT e.seq, e.id, e.from_id, e.to_id, e.edge_type, json(e.properties), \
         e.version, e.created_at, e.updated_at, e.fingerprint, s.seq, s.type, s.state, t.seq, \
         t.type, t.state \
         FROM edges e JOIN items s ON s.id = e.from_id JOIN items t ON t.id = e.to_id \
         WHERE e.seq > ?1 ORDER BY e.seq LIMIT ?2",
    )?;
    let found = statement.query_map([after, limit], |row| {
        Ok((
            edge_of(row)?,
            End {
                seq: row.get(10)?,
                type_id: row.get(11)?,
                state: row.get(12)?,
            },
            End {
                seq: row.get(13)?,
                type_id: row.get(14)?,
                state: row.get(15)?,
            },
        ))
    })?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use rusqlite::{Connection, StatementStatus, params};

    use super::*;

    const BULK: i64 = 20_000;
    const OWNER_ITEMS: i64 = 2_000;

    fn item(db: &Connection, id: &str, type_id: &str, source: &str) {
        db.execute(
            "INSERT INTO items (id, type, state, tier, source, version, schema_version, \
             occurred_at, created_at, updated_at, last_activity_at, properties) \
             VALUES (?1, ?2, 'active', 'library', ?3, 1, 1, '2026-01-01T00:00:00.000Z', \
             '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z', \
             '2026-01-01T00:00:00.000Z', jsonb('{}'))",
            params![id, type_id, source],
        )
        .unwrap();
    }

    fn edge(db: &Connection, at: i64, from: &str, to: &str, edge_type: &str) -> String {
        let id = format!("edge-{at:06}");
        let stamp = format!(
            "2026-02-01T{:02}:{:02}:{:02}.000Z",
            at / 3600,
            at / 60 % 60,
            at % 60
        );
        db.execute(
            "INSERT INTO edges (id, from_id, to_id, edge_type, properties, version, \
             created_at, updated_at) VALUES (?1, ?2, ?3, ?4, jsonb('{}'), 1, ?5, ?5)",
            params![id, from, to, edge_type, stamp],
        )
        .unwrap();
        id
    }

    struct Held {
        db: Connection,
        own: Vec<String>,
        notes: Vec<String>,
        references: Vec<String>,
    }

    fn held() -> Held {
        let db = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&db).unwrap();
        let tx = db.unchecked_transaction().unwrap();
        for at in 0..OWNER_ITEMS {
            item(&tx, &format!("owner-{at}"), "acme.ticket", "owner");
        }
        let mut at = 0;
        let mut next = |from: &str, to: &str, edge_type: &str| {
            at += 1;
            edge(&tx, at, from, to, edge_type)
        };
        let mut own = Vec::new();
        let mut notes = Vec::new();
        let mut references = Vec::new();
        for n in 0..20 {
            item(&tx, &format!("own-{n}"), "acme.ticket", "connector");
            own.push(next(&format!("own-{n}"), "owner-0", "mock.bench"));
        }
        for n in 0..5 {
            item(&tx, &format!("note-{n}"), "core.note", "owner");
            notes.push(next(&format!("note-{n}"), "owner-0", "mock.bench"));
        }
        for n in 1..=3 {
            references.push(next("owner-0", &format!("owner-{n}"), "references"));
        }
        for n in 0..BULK {
            let from = format!("owner-{}", n % OWNER_ITEMS);
            let to = format!("owner-{}", 1 + n / OWNER_ITEMS);
            next(&from, &to, "mock.bench");
        }
        tx.commit().unwrap();
        Held {
            db,
            own,
            notes,
            references,
        }
    }

    fn first_page(page_limit: i64, edge_types: &[String]) -> Page<'_> {
        Page {
            from: None,
            to: None,
            edge_types,
            catalog_types: &[],
            updated_after: None,
            updated_before: None,
            after: None,
            by_change: false,
            limit: page_limit,
        }
    }

    fn read_page(
        tx: &Transaction<'_>,
        asked: &Page<'_>,
        from: Option<&Reach>,
        keeps: impl Fn(&str) -> bool,
    ) -> Vec<Edge> {
        page(tx, asked, from, keeps, 0).unwrap().records
    }

    fn read(held: &Held, page: &Page<'_>, from: Option<&Reach>) -> (Vec<String>, i32) {
        let tx = held.db.unchecked_transaction().unwrap();
        let found = read_page(&tx, page, from, |_| true);
        let steps = page_statements(page, from)
            .iter()
            .map(|sql| {
                tx.prepare_cached(&sql.text)
                    .unwrap()
                    .get_status(StatementStatus::VmStep)
            })
            .sum();
        let mut ids: Vec<String> = found.into_iter().map(|edge| edge.id).collect();
        ids.sort();
        (ids, steps)
    }

    #[test]
    fn a_narrow_page_reads_by_index_what_its_caller_reads_and_not_the_whole_table() {
        let held = held();
        let none: [String; 0] = [];
        let page = first_page(101, &none);
        // Witness: the owner's page stops at its limit near the newest edge.
        let (whole, whole_steps) = read(&held, &page, None);
        assert_eq!(whole.len(), 101);
        // A walk of the window and the owner's page, far under a walk of the table's 20,000 edges.
        let bound = 40 * WINDOW + i64::from(whole_steps);

        let references = ["references".to_string()];
        let both = ["mock.bench".to_string(), "references".to_string()];
        let last = BULK + 28;
        let newest: Vec<String> = (last - 100..=last)
            .map(|at| format!("edge-{at:06}"))
            .collect();
        let readers: [(&str, Page<'_>, Option<Reach>, &[String]); 4] = [
            (
                "most of the table",
                first_page(101, &both),
                Some(Reach::testing(&["acme.ticket", "core.note"], &[], &[])),
                &newest,
            ),
            (
                "a connector's own items",
                first_page(101, &none),
                Some(Reach::testing_own(&["acme.ticket"], "connector")),
                &held.own,
            ),
            (
                "one edge type",
                first_page(101, &references),
                None,
                &held.references,
            ),
            (
                "one item type",
                first_page(101, &none),
                Some(Reach::testing(&["core.note"], &[], &[])),
                &held.notes,
            ),
        ];
        for (name, page, reach, expected) in readers {
            let (ids, steps) = read(&held, &page, reach.as_ref());
            let mut expected = expected.to_vec();
            expected.sort();
            assert_eq!(ids, expected, "{name}");
            assert!(
                i64::from(steps) < bound,
                "{name}: {steps} steps for {} edges, against {whole_steps} for the owner's page of 101",
                expected.len()
            );
        }
    }

    fn counted(held: &Held, kinds: &[String], from: &Reach) -> (HashMap<String, i64>, i32) {
        let tx = held.db.unchecked_transaction().unwrap();
        let counts = tally(&tx, kinds, Some(from)).unwrap();
        let sql = tally_sql(&tx, kinds, Some(from)).unwrap();
        let steps = tx
            .prepare_cached(&sql.text)
            .unwrap()
            .get_status(StatementStatus::VmStep);
        (counts, steps)
    }

    fn walked(held: &Held, kinds: &[String], from: &Reach) -> HashMap<String, i64> {
        let tx = held.db.unchecked_transaction().unwrap();
        let every = first_page(2 * BULK, kinds);
        let mut counts = HashMap::new();
        for edge in read_page(&tx, &every, Some(from), |_| true) {
            *counts.entry(edge.edge_type).or_insert(0) += 1;
        }
        counts
    }

    #[test]
    fn a_restricted_count_costs_what_the_smaller_of_its_two_sides_holds() {
        let held = held();
        let sparse = vec!["references".to_string()];
        let dense = vec!["mock.bench".to_string()];
        let both = vec!["mock.bench".to_string(), "references".to_string()];
        let wide = Reach::testing(&["acme.ticket", "core.note"], &[], &[]);
        let few = Reach::testing(&["core.note"], &[], &[]);
        let sourced = Reach::testing(&["core.note"], &["acme.ticket"], &["connector"]);
        let own = Reach::testing_own(&["acme.ticket"], "connector");
        for reach in [&wide, &few, &sourced, &own] {
            for kinds in [&sparse, &dense, &both] {
                assert_eq!(counted(&held, kinds, reach).0, walked(&held, kinds, reach));
            }
        }
        // Witness: a dense type under a wide reach takes steps for each of its edges.
        let (counts, every) = counted(&held, &dense, &wide);
        assert_eq!(counts["mock.bench"], BULK + 25);
        assert!(i64::from(every) > BULK, "{every}");
        // Far under a step for each of the 2,000 items or the 20,000 edges.
        for (name, kinds, reach) in [
            ("a sparse type under a wide reach", &sparse, &wide),
            ("a dense type under a small reach", &dense, &few),
        ] {
            let (_, steps) = counted(&held, kinds, reach);
            assert!(i64::from(steps) < OWNER_ITEMS / 4, "{name}: {steps}");
        }
    }

    #[test]
    fn an_orphan_edge_a_narrowed_key_reads_stays_on_its_page() {
        let db = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&db).unwrap();
        item(&db, "a", "acme.ticket", "owner");
        item(&db, "b", "acme.ticket", "owner");
        edge(&db, 1, "a", "b", "acme.gone");
        let catalog = crate::app::catalog::Catalog::shipped();
        let reads = |kind: &str| kind != "references";
        let every: Vec<String> = catalog.edge_kinds().map(|k| k.id.clone()).collect();
        let kinds: Vec<String> = every.iter().filter(|k| reads(k)).cloned().collect();
        let narrowed = Page {
            catalog_types: &every,
            ..first_page(10, &kinds)
        };
        let tx = db.unchecked_transaction().unwrap();
        let before = read_page(&tx, &first_page(10, &[]), None, reads);
        assert_eq!(before.len(), 1, "witness: the whole page shows it");
        let after = read_page(&tx, &narrowed, None, reads);
        assert_eq!(after.len(), 1, "the narrowed page drops it");
        let reach = Reach::testing(&["acme.ticket"], &[], &[]);
        let windowed = read_page(&tx, &narrowed, Some(&reach), reads);
        assert_eq!(windowed.len(), 1, "the narrowed window drops it");
        let none: Vec<String> = Vec::new();
        let reads_none = Page {
            catalog_types: &every,
            ..first_page(10, &none)
        };
        let only = read_page(&tx, &reads_none, None, |_| true);
        assert_eq!(only.len(), 1, "a key reading no catalog type loses it");
        let references = vec!["references".to_string()];
        let unread = |kind: &str| kind != "acme.gone";
        assert_eq!(
            with_orphans(&tx, &references, &every, unread).unwrap(),
            references,
            "an orphan type the key does not read joins its one-type page"
        );
        assert_eq!(
            with_orphans(&tx, &references, &every, reads).unwrap(),
            vec!["acme.gone".to_string(), "references".to_string()],
        );
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 33
        }
        fn pick(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    const TYPES: [&str; 3] = ["acme.a", "acme.b", "acme.c"];
    const SOURCES: [&str; 3] = ["s1", "s2", "conn"];
    const KINDS: [&str; 3] = ["k1", "k2", "k3"];

    fn stamp(at: u64) -> String {
        format!(
            "2026-02-01T{:02}:{:02}:{:02}.000Z",
            at / 3600,
            at / 60 % 60,
            at % 60
        )
    }

    fn put_edge(db: &Connection, rng: &mut Rng, from: &str, kind: &str, created: u64) {
        let id = format!("e-{:010x}", rng.next());
        let to = format!("it-{}", rng.pick(90));
        let updated = created + rng.pick(2000);
        db.execute(
            "INSERT OR IGNORE INTO edges (id, from_id, to_id, edge_type, properties, version, \
             created_at, updated_at) VALUES (?1, ?2, ?3, ?4, jsonb('{}'), 1, ?5, ?6)",
            params![id, from, to, kind, stamp(created), stamp(updated)],
        )
        .unwrap();
    }

    fn mixed(rng: &mut Rng) -> Connection {
        let db = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&db).unwrap();
        for n in 0..90u64 {
            item(
                &db,
                &format!("it-{n}"),
                TYPES[(n % 3) as usize],
                SOURCES[(n / 3 % 3) as usize],
            );
        }
        let mut at = 0u64;
        for _block in 0..14 {
            let len = [5u64, 300, 1500, 2600][rng.pick(4) as usize];
            let combos = 1 + rng.pick(3);
            let tag = rng.pick(9);
            let kinds = 1 + rng.pick(3);
            for _ in 0..len {
                let combo = (tag + rng.pick(combos)) % 9;
                let from = format!("it-{}", (combo % 3) + 3 * (combo / 3) + 9 * rng.pick(10));
                let kind = KINDS[((tag + rng.pick(kinds)) % 3) as usize];
                at += rng.pick(2);
                put_edge(&db, rng, &from, kind, at);
            }
        }
        db
    }

    struct Row {
        id: String,
        from_id: String,
        to_id: String,
        kind: String,
        created: String,
        updated: String,
        type_id: String,
        source: String,
    }

    fn all_rows(db: &Connection) -> Vec<Row> {
        let mut statement = db
            .prepare(
                "SELECT e.id, e.from_id, e.to_id, e.edge_type, e.created_at, e.updated_at, \
                 f.type, f.source FROM edges e JOIN items f ON f.id = e.from_id",
            )
            .unwrap();
        statement
            .query_map([], |r| {
                Ok(Row {
                    id: r.get(0)?,
                    from_id: r.get(1)?,
                    to_id: r.get(2)?,
                    kind: r.get(3)?,
                    created: r.get(4)?,
                    updated: r.get(5)?,
                    type_id: r.get(6)?,
                    source: r.get(7)?,
                })
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    fn scanned(
        all: &[Row],
        page: &Page<'_>,
        reads: &dyn Fn(&Row) -> bool,
        keeps: &dyn Fn(&str) -> bool,
    ) -> Vec<String> {
        let mut rows: Vec<&Row> = all
            .iter()
            .filter(|r| page.from.is_none_or(|f| r.from_id == f))
            .filter(|r| page.to.is_none_or(|t| r.to_id == t))
            .filter(|r| page.edge_types.is_empty() || page.edge_types.contains(&r.kind))
            .filter(|r| page.updated_after.is_none_or(|a| r.updated.as_str() >= a))
            .filter(|r| page.updated_before.is_none_or(|b| r.updated.as_str() < b))
            .filter(|r| reads(r) && keeps(&r.kind))
            .collect();
        let key = |r: &&Row| {
            if page.by_change {
                (r.updated.clone(), r.id.clone())
            } else {
                (r.created.clone(), r.id.clone())
            }
        };
        rows.sort_by_key(key);
        if !page.by_change {
            rows.reverse();
        }
        rows.into_iter()
            .filter(|r| match page.after {
                None => true,
                Some(after) if page.by_change => key(r) > *after,
                Some(after) => key(r) < *after,
            })
            .take(page.limit as usize)
            .map(|r| r.id.clone())
            .collect()
    }

    #[test]
    fn a_vendor_holds_an_edge_of_a_type_whether_or_not_it_is_registered() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        conn.pragma_update(None, "foreign_keys", false).unwrap();
        let tx = conn.transaction().unwrap();
        for (seq, kind) in [
            (1, "references"),
            (2, "app.kept.owns"),
            (3, "app.near2.owns"),
            (4, "app.deep.a.b"),
        ] {
            tx.execute(
                "INSERT INTO edges (seq, id, from_id, to_id, edge_type, properties, version, \
                 created_at, updated_at) \
                 VALUES (?1, printf('edge-%d', ?1), 'a', 'b', ?2, jsonb('{}'), 1, '', '')",
                params![seq, kind],
            )
            .unwrap();
        }
        let vendor = |name: &str| {
            holds_type_under(&tx, name, |id| {
                crate::app::vendors::vendor_of(id) == Some(name)
            })
            .unwrap()
        };
        assert!(
            vendor("app.kept"),
            "the witness: an edge is of a type there"
        );
        assert!(vendor("app.near2"));
        assert!(!vendor("app.near"), "a longer vendor name is not under it");
        assert!(
            !vendor("app.deep"),
            "a deeper id is not a type of the vendor"
        );
        assert!(!vendor("app.none"));
    }

    #[test]
    fn a_narrowed_page_answers_as_one_ordered_scan_does_page_by_page() {
        let mut rng = Rng(7);
        let db = mixed(&mut rng);
        let total: i64 = db
            .query_row("SELECT COUNT(*) FROM edges", [], |r| r.get(0))
            .unwrap();
        let none: Vec<String> = Vec::new();
        let k1k3 = vec!["k1".to_string(), "k3".to_string()];
        let k2 = vec!["k2".to_string()];
        let k1k2 = vec!["k1".to_string(), "k2".to_string()];
        type Reads = Box<dyn Fn(&Row) -> bool>;
        type Case<'a> = (
            &'a str,
            Option<Reach>,
            Reads,
            &'a Vec<String>,
            bool,
            Option<&'a str>,
        );
        let cases: Vec<Case<'_>> = vec![
            (
                "open a, held b to s1",
                Some(Reach::testing(&["acme.a"], &["acme.b"], &["s1"])),
                Box::new(|r: &Row| {
                    r.type_id == "acme.a" || (r.type_id == "acme.b" && r.source == "s1")
                }),
                &none,
                false,
                None,
            ),
            (
                "own c under conn",
                Some(Reach::testing_own(&["acme.c"], "conn")),
                Box::new(|r: &Row| r.type_id == "acme.c" && r.source == "conn"),
                &none,
                false,
                None,
            ),
            (
                "own c under conn, by change",
                Some(Reach::testing_own(&["acme.c"], "conn")),
                Box::new(|r: &Row| r.type_id == "acme.c" && r.source == "conn"),
                &none,
                true,
                None,
            ),
            (
                "open c, k1 and k3",
                Some(Reach::testing(&["acme.c"], &[], &[])),
                Box::new(|r: &Row| r.type_id == "acme.c"),
                &k1k3,
                false,
                None,
            ),
            (
                "k1 and k2, no reach",
                None,
                Box::new(|_: &Row| true),
                &k1k2,
                false,
                None,
            ),
            (
                "k2, no reach, by change",
                None,
                Box::new(|_: &Row| true),
                &k2,
                true,
                None,
            ),
            (
                "k2 and held a, by change after a time",
                Some(Reach::testing(&[], &["acme.a"], &["s2"])),
                Box::new(|r: &Row| r.type_id == "acme.a" && r.source == "s2"),
                &k2,
                true,
                Some("2026-02-01T01:00:00.000Z"),
            ),
            (
                "into one item, own a",
                Some(Reach::testing_own(&["acme.a"], "conn")),
                Box::new(|r: &Row| {
                    r.type_id == "acme.a" && r.source == "conn" && r.to_id == "it-4"
                }),
                &none,
                false,
                None,
            ),
        ];
        let keeps = |kind: &str| kind != "k3";
        let mut pages_checked = 0;
        let mut fell_back = 0;
        for (name, reach, reads, kinds, by_change, after_time) in &cases {
            for limit in [1i64, 7, 101, 150] {
                let mut after: Option<Position> = None;
                let mut seen = std::collections::HashSet::new();
                let mut walked_all = Vec::new();
                let mut writes = Rng(limit as u64 * 31);
                let mut rows_now = all_rows(&db);
                let mut pages = 0;
                loop {
                    let page = Page {
                        from: None,
                        to: name.starts_with("into").then_some("it-4"),
                        edge_types: kinds,
                        catalog_types: &[],
                        updated_after: *after_time,
                        updated_before: None,
                        after: after.as_ref(),
                        by_change: *by_change,
                        limit: limit + 1,
                    };
                    let tx = db.unchecked_transaction().unwrap();
                    let got: Vec<Edge> = read_page(&tx, &page, reach.as_ref(), keeps);
                    if let Some(window) = window_of(&page, reach.as_ref()) {
                        let mut w = answers::Page::new(page.limit);
                        let walked =
                            walk_window(&tx, &page, reach.as_ref(), window, keeps, &mut w).unwrap();
                        if !w.more && walked >= window {
                            fell_back += 1;
                        }
                    }
                    drop(tx);
                    let got_ids: Vec<String> = got.iter().map(|e| e.id.clone()).collect();
                    let want = scanned(&rows_now, &page, reads.as_ref(), &keeps);
                    assert_eq!(got_ids, want, "{name}, limit {limit}, after {after:?}");
                    pages_checked += 1;
                    let more = got.len() as i64 > limit;
                    let shown = &got[..got.len().min(limit as usize)];
                    for e in shown {
                        assert!(seen.insert(e.id.clone()), "{name}: {} twice", e.id);
                        walked_all.push(e.id.clone());
                    }
                    if !more {
                        break;
                    }
                    let last = shown.last().unwrap();
                    after = Some(if *by_change {
                        (last.updated_at.clone(), last.id.clone())
                    } else {
                        (last.created_at.clone(), last.id.clone())
                    });
                    pages += 1;
                    if pages % 10 == 0 {
                        // An edge written while paging, at a time on either side of the cursor.
                        let from = format!("it-{}", writes.pick(90));
                        let kind = KINDS[writes.pick(3) as usize];
                        let created = writes.pick(30_000);
                        put_edge(&db, &mut writes, &from, kind, created);
                        rows_now = all_rows(&db);
                    }
                    if pages >= 150 {
                        break;
                    }
                }
                assert!(walked_all.len() as i64 <= total + 1_000, "{name}");
            }
        }
        assert!(
            fell_back > 10,
            "only {fell_back} pages fell back past the window"
        );
        eprintln!("{pages_checked} pages checked, {fell_back} fell back, {total} edges");
    }
}
