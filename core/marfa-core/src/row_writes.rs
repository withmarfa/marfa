use crate::store::Cached;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};

use marfa_rules::number;
use marfa_rules::rows;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::error::CoreError;
use crate::model::{QueuedWrite, RowConflict, Verdict, WriteKind};
use crate::{Result, store, tables};

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Op {
    Put {
        id: String,
        values: Map<String, Value>,
    },
    Patch {
        id: String,
        values: Map<String, Value>,
    },
    Delete {
        id: String,
        /// The row's version the delete was made against, where it was read from the server.
        version: Option<i64>,
    },
}

/// What a batch's answer said of a row it left: the version it made, and the one it replaced.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Made {
    version: i64,
    previous: Option<i64>,
}

impl Made {
    /// Whether a state or a write made against `against` stands on what the batch made: a `put` left the row wholly the writer's own, and any other write only where the batch replaced the version named.
    fn follows(self, put: bool, against: Option<i64>) -> bool {
        put || against == self.previous
    }
}

impl Op {
    pub(crate) fn id(&self) -> &str {
        match self {
            Op::Put { id, .. } | Op::Patch { id, .. } | Op::Delete { id, .. } => id,
        }
    }

    pub(crate) fn name(&self) -> &'static str {
        match self {
            Op::Put { .. } => "put",
            Op::Patch { .. } => "patch",
            Op::Delete { .. } => "delete",
        }
    }

    fn values(&self) -> Option<&Map<String, Value>> {
        match self {
            Op::Put { values, .. } | Op::Patch { values, .. } => Some(values),
            Op::Delete { .. } => None,
        }
    }

    pub(crate) fn printed(&self) -> Value {
        match self {
            Op::Put { id, values } => json!({ "op": "put", "id": id, "values": values }),
            Op::Patch { id, values } => json!({ "op": "patch", "id": id, "values": values }),
            Op::Delete {
                id,
                version: Some(version),
            } => json!({ "op": "delete", "id": id, "version": version }),
            Op::Delete { id, version: None } => json!({ "op": "delete", "id": id }),
        }
    }
}

fn refused(refused: rows::Refused) -> CoreError {
    CoreError::Validation {
        server: None,
        code: "validation_error".into(),
        message: refused.sentence(),
        details: None,
    }
}

fn refused_at(index: usize, path: &str, message: &str) -> CoreError {
    refused(rows::Refused::at(index, path, message))
}

/// An id-less `put` is given one here, so every send is the same batch.
fn operations(sent: &[Value]) -> Result<Vec<Op>> {
    rows::batch(sent, rows::MAX_OPERATIONS)
        .map_err(refused)?
        .into_iter()
        .enumerate()
        .map(|(index, op)| match op {
            rows::Op::Patch {
                expect: Some(_), ..
            }
            | rows::Op::Delete {
                expect: Some(_), ..
            } => Err(refused_at(
                index,
                "/expect",
                "A device judges a write against the rows it holds, so it sends no expect.",
            )),
            rows::Op::Put { read: Some(_), .. } | rows::Op::Patch { read: Some(_), .. } => {
                Err(refused_at(
                    index,
                    "/version",
                    "A device judges a put or a patch against the rows it holds, so it names no version.",
                ))
            }
            rows::Op::Delete {
                read: Some(rows::Read {
                    fingerprint: Some(_),
                    ..
                }),
                ..
            } => Err(refused_at(
                index,
                "/fingerprint",
                "A device judges a delete against the version it holds, so it names no fingerprint.",
            )),
            rows::Op::Put { id, values, .. } => Ok(Op::Put {
                id: id.unwrap_or_else(|| Uuid::now_v7().to_string()),
                values,
            }),
            rows::Op::Patch { id, values, .. } => Ok(Op::Patch { id, values }),
            rows::Op::Delete { id, read, .. } => Ok(Op::Delete {
                id,
                version: read.map(|read| read.version),
            }),
        })
        .collect()
}

pub(crate) fn queued_ops(body: &Value) -> Result<Vec<Op>> {
    let sent = body
        .get("operations")
        .and_then(Value::as_array)
        .ok_or_else(|| CoreError::Store("a queued row write holds no operations".into()))?;
    operations(sent).map_err(|error| {
        CoreError::Store(format!(
            "a queued row write holds a batch this build cannot read: {error}"
        ))
    })
}

fn judge_values(
    index: usize,
    columns: &Map<String, Value>,
    values: &Map<String, Value>,
    complete: bool,
    kept: &[String],
) -> Result<()> {
    rows::refuse_inexact_values(index, values).map_err(refused)?;
    marfa_rules::validation::row_values(columns, values, complete, kept).map_err(
        |error| match error.fields.first() {
            Some(field) => refused_at(index, &format!("/values{}", field.path), &field.message),
            None => refused_at(index, "/values", &error.message),
        },
    )
}

struct Known {
    exists: Option<bool>,
    /// Withheld columns make these values a lower bound on the row's size.
    values: Option<Map<String, Value>>,
    /// The columns the server keeps a `put` from replacing, where the copy knows them.
    withheld: Option<Vec<String>>,
}

fn known_row(conn: &Connection, item: &str, table: &str, id: &str, laid: bool) -> Result<Known> {
    if !laid {
        return Ok(Known {
            exists: None,
            values: None,
            withheld: None,
        });
    }
    Ok(match held_row(conn, item, table, id)? {
        Some(held) => Known {
            exists: Some(true),
            values: Some(held.values),
            withheld: Some(held.withheld),
        },
        None => Known {
            exists: Some(false),
            values: Some(Map::new()),
            withheld: Some(Vec::new()),
        },
    })
}

fn judge_rows(
    conn: &Connection,
    item: &str,
    table: &str,
    columns: &Map<String, Value>,
    ops: &[Op],
    sent: &[Value],
    laid: bool,
) -> Result<()> {
    let item_columns: Vec<String> = columns
        .iter()
        .filter(|(_, column)| {
            column.get("type").and_then(Value::as_str) == Some(marfa_rules::schema::ITEM_KIND)
        })
        .map(|(name, _)| name.clone())
        .collect();
    let mut rows: BTreeMap<String, Known> = BTreeMap::new();
    for (index, op) in ops.iter().enumerate() {
        if !rows.contains_key(op.id()) {
            rows.insert(
                op.id().to_string(),
                known_row(conn, item, table, op.id(), laid)?,
            );
        }
        let row = rows.get_mut(op.id()).expect("the row was just noted");
        match op {
            Op::Put { values, .. } => {
                let fresh = sent[index].get("id").is_none();
                // A value in an item column may be one the row keeps from the key's sight.
                let kept = match (&row.withheld, fresh) {
                    (_, true) => Vec::new(),
                    (Some(withheld), false) => withheld.clone(),
                    (None, false) => item_columns.clone(),
                };
                judge_values(index, columns, values, true, &kept)?;
                let next: Map<String, Value> = values
                    .iter()
                    .filter(|(_, value)| !value.is_null())
                    .map(|(column, value)| (column.clone(), value.clone()))
                    .collect();
                rows::refuse_wide(index, &next).map_err(refused)?;
                row.exists = Some(true);
                row.values = Some(next);
            }
            Op::Patch { values, .. } => match row.values.as_mut() {
                Some(held) if row.exists == Some(true) => {
                    for (column, value) in values {
                        if value.is_null() {
                            held.shift_remove(column);
                        } else {
                            held.insert(column.clone(), value.clone());
                        }
                    }
                    rows::refuse_wide(index, held).map_err(refused)?;
                }
                _ => row.values = None,
            },
            Op::Delete { .. } => {
                row.exists = Some(false);
                row.values = None;
                row.withheld = Some(Vec::new());
            }
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
struct Held {
    values: Map<String, Value>,
    withheld: Vec<String>,
    updated_at: String,
    /// The server's, which this device's writes keep until an answer or an event gives another.
    version: Option<i64>,
}

fn held_row(conn: &Connection, item: &str, table: &str, id: &str) -> Result<Option<Held>> {
    let row: Option<(String, Option<String>, String, Option<i64>)> = conn
        .prepare_cached(
            "SELECT body, withheld, updated_at, version FROM table_rows
              WHERE item_id = ?1 AND name = ?2 AND id = ?3",
        )?
        .query_row(params![item, table, id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .optional()?;
    row.map(|(body, withheld, updated_at, version)| {
        read_held(&body, withheld.as_deref(), updated_at, version)
    })
    .transpose()
}

fn read_held(
    body: &str,
    withheld: Option<&str>,
    updated_at: String,
    version: Option<i64>,
) -> Result<Held> {
    let values = match serde_json::from_str(body)? {
        Value::Object(values) => values,
        _ => {
            return Err(CoreError::Store(
                "a held row's values are not an object".into(),
            ));
        }
    };
    let withheld = match withheld {
        Some(text) => serde_json::from_str(text)?,
        None => Vec::new(),
    };
    Ok(Held {
        values,
        withheld,
        updated_at,
        version,
    })
}

fn whole(conn: &Connection, item: &str, table: &str) -> Result<bool> {
    Ok(tables::state(conn, item, table)?.as_deref() == Some(tables::WHOLE))
}

fn columns_of(conn: &Connection, item: &str, table: &str) -> Result<Map<String, Value>> {
    let tables = tables::of_item(conn, item)?;
    let definition = tables.get(table).ok_or_else(|| CoreError::NotFound {
        server: None,
        code: "table_not_found".into(),
        message: format!("the type of {item} declares no table {table}"),
    })?;
    Ok(definition
        .get("columns")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default())
}

fn refuse_unheld(
    conn: &Connection,
    completeness: crate::model::Completeness,
    item: &str,
) -> Result<()> {
    store::refuse_removing(conn, item)?;
    if !store::item_held(conn, item)? {
        store::refuse_unless_held(completeness)?;
        return Err(CoreError::NotFound {
            server: None,
            code: "item_not_found".into(),
            message: format!("{item} is not an item this copy holds"),
        });
    }
    Ok(())
}

/// The row write this one follows (`queue-and-verdicts/follows-write-ahead`).
fn row_write_ahead(conn: &Connection, item: &str, table: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row_cached(
            "SELECT id FROM queue
              WHERE item_id = ?1 AND row_table = ?2 AND kind IN (?3, ?4)
                AND (verdict IS NULL OR verdict NOT IN (?5, ?6))
              ORDER BY seq DESC LIMIT 1",
            params![
                item,
                table,
                WriteKind::WriteRows.as_str(),
                WriteKind::UndoRows.as_str(),
                Verdict::Accepted.as_str(),
                Verdict::Conflicted.as_str(),
            ],
            |row| row.get(0),
        )
        .optional()?)
}

fn enqueue(
    conn: &Connection,
    kind: WriteKind,
    item: &str,
    table: &str,
    payload: &Value,
    read: Option<&Value>,
) -> Result<QueuedWrite> {
    let depends_on = store::untaken_creates_for_item(conn, item)?;
    let follows = row_write_ahead(conn, item, table)?;
    let queued = store::enqueue(
        conn,
        &store::NewWrite {
            kind,
            item_id: Some(item),
            to_id: None,
            edge_id: None,
            namespace: None,
            tag: None,
            blob: None,
            base_version: None,
            payload: &number::json(payload),
            depends_on: &depends_on,
        },
    )?;
    conn.execute_cached(
        "UPDATE queue SET row_table = ?2, follows = ?3, read = ?4 WHERE id = ?1",
        params![queued.id, table, follows, read.map(number::json)],
    )?;
    store::queued_write(conn, &queued.id)?
        .ok_or_else(|| CoreError::Store("the queued write vanished".into()))
}

pub(crate) fn write(
    conn: &mut Connection,
    item: &str,
    table: &str,
    sent: &[Value],
) -> Result<QueuedWrite> {
    let completeness = store::refuse_unless_writable(conn)?;
    refuse_unheld(conn, completeness, item)?;
    let columns = columns_of(conn, item, table)?;
    let mut ops = operations(sent)?;
    for (index, op) in ops.iter().enumerate() {
        if let Some(values) = op.values() {
            judge_values(index, &columns, values, false, &[])?;
        }
    }
    let tx = conn.transaction()?;
    let laid = whole(&tx, item, table)?;
    let mut read = Map::new();
    if laid {
        // A delete that names no version is made against the one the copy last had from the server.
        for op in &mut ops {
            if let Op::Delete {
                id,
                version: version @ None,
            } = op
            {
                *version = answered_version(&tx, item, table, id)?;
            }
        }
        for (index, op) in ops.iter().enumerate() {
            let shown = held_row(&tx, item, table, op.id())?;
            if let (Some(shown), Some(values)) = (&shown, op.values())
                && let Some(column) = shown
                    .withheld
                    .iter()
                    .find(|column| values.contains_key(*column))
            {
                return Err(CoreError::Forbidden {
                    server: None,
                    code: "forbidden".into(),
                    message: format!(
                        "operation {index} names the column {column}, whose value names an item this key may not read"
                    ),
                });
            }
            if !read.contains_key(op.id()) {
                read.insert(
                    op.id().to_string(),
                    shown.map_or(Value::Null, |shown| Value::Object(shown.values)),
                );
            }
        }
    }
    judge_rows(&tx, item, table, &columns, &ops, sent, laid)?;
    let payload = json!({ "operations": ops.iter().map(Op::printed).collect::<Vec<_>>() });
    let read = laid.then(|| json!({ "rows": read }));
    let queued = enqueue(
        &tx,
        WriteKind::WriteRows,
        item,
        table,
        &payload,
        read.as_ref(),
    )?;
    // A cleared queue gives a `seq` again, while a write it held can still lie on the row under its own.
    let seq: i64 = tx.query_row_cached(
        "UPDATE queue SET seq = queued_seq WHERE id = ?1 RETURNING seq",
        [&queued.id],
        |row| row.get(0),
    )?;
    let ids = record_laid(&tx, &queued.id, seq, item, table, &ops, &queued.queued_at)?;
    if laid {
        for id in &ids {
            lay(&tx, item, table, id)?;
        }
        tables::past_cap(&tx, item, table)?;
    }
    tx.commit()?;
    Ok(queued)
}

pub(crate) fn record_laid(
    conn: &Connection,
    write_id: &str,
    seq: i64,
    item: &str,
    table: &str,
    ops: &[Op],
    at: &str,
) -> Result<BTreeSet<String>> {
    let mut named = conn.prepare_cached(
        "INSERT INTO rows_laid (write_id, seq, item_id, name, id, ops, at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?;
    let ids: BTreeSet<String> = ops.iter().map(|op| op.id().to_string()).collect();
    for id in &ids {
        let on_row: Vec<Value> = ops
            .iter()
            .filter(|op| op.id() == id)
            .map(Op::printed)
            .collect();
        named.execute(params![
            write_id,
            seq,
            item,
            table,
            id,
            number::json(&Value::Array(on_row)),
            at
        ])?;
    }
    Ok(ids)
}

pub(crate) fn undo(
    conn: &mut Connection,
    item: &str,
    table: &str,
    batch: &str,
) -> Result<QueuedWrite> {
    let completeness = store::refuse_unless_writable(conn)?;
    refuse_unheld(conn, completeness, item)?;
    columns_of(conn, item, table)?;
    if marfa_rules::validation::id("batch", batch).is_err() {
        return Err(CoreError::Invalid(format!("{batch} is not a batch id")));
    }
    let tx = conn.transaction()?;
    let queued = enqueue(
        &tx,
        WriteKind::UndoRows,
        item,
        table,
        &json!({ "batch": batch }),
        None,
    )?;
    tx.commit()?;
    Ok(queued)
}

struct Laid {
    seq: i64,
    ops: Vec<Op>,
    at: String,
    /// What its answer said it made, once the server has taken it.
    made: Option<Made>,
}

type StoredLaid = (i64, String, String, Option<i64>, Option<i64>);

fn stored_laid(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredLaid> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
    ))
}

fn read_laid((seq, ops, at, version, previous): StoredLaid) -> Result<Laid> {
    Ok(Laid {
        seq,
        ops: queued_ops(&json!({ "operations": serde_json::from_str::<Value>(&ops)? }))?,
        at,
        made: version.map(|version| Made { version, previous }),
    })
}

fn laid_over(conn: &Connection, item: &str, table: &str, id: &str) -> Result<Vec<Laid>> {
    let mut query = conn.prepare_cached(
        "SELECT l.seq, l.ops, l.at, l.version, l.previous
           FROM rows_laid l LEFT JOIN queue q ON q.id = l.write_id
          WHERE l.item_id = ?1 AND l.name = ?2 AND l.id = ?3
            AND (l.batch IS NOT NULL
                 OR (q.id IS NOT NULL AND (q.verdict IS NULL OR q.verdict = ?4)))
          ORDER BY l.seq",
    )?;
    let rows = query.query_map(
        params![item, table, id, Verdict::Blocked.as_str()],
        stored_laid,
    )?;
    rows.map(|row| read_laid(row?)).collect()
}

fn puts(ops: &[Op], id: &str) -> bool {
    ops.iter()
        .any(|op| op.id() == id && matches!(op, Op::Put { .. }))
}

/// `row` as a write the server took left its version.
fn advance(mut row: Option<Held>, ops: &[Op], id: &str, made: Option<Made>) -> Option<Held> {
    if let (Some(row), Some(made)) = (row.as_mut(), made)
        && made.follows(puts(ops, id), row.version)
    {
        row.version = Some(made.version);
    }
    row
}

fn lay_one(row: Option<Held>, laid: &Laid, id: &str) -> Option<Held> {
    advance(
        apply(row, &laid.ops, id, &laid.at),
        &laid.ops,
        id,
        laid.made,
    )
}

fn apply(row: Option<Held>, ops: &[Op], id: &str, at: &str) -> Option<Held> {
    let mut row = row;
    for op in ops.iter().filter(|op| op.id() == id) {
        row = match (op, row) {
            (Op::Put { values, .. }, before) => Some(Held {
                values: values
                    .iter()
                    .filter(|(_, value)| !value.is_null())
                    .map(|(column, value)| (column.clone(), value.clone()))
                    .collect(),
                version: before.as_ref().and_then(|before| before.version),
                withheld: before.map(|before| before.withheld).unwrap_or_default(),
                updated_at: at.to_string(),
            }),
            (Op::Patch { values, .. }, Some(mut before)) => {
                for (column, value) in values {
                    if value.is_null() {
                        before.values.shift_remove(column);
                    } else {
                        before.values.insert(column.clone(), value.clone());
                    }
                }
                before.updated_at = at.to_string();
                Some(before)
            }
            (Op::Patch { .. }, None) => None,
            (Op::Delete { .. }, _) => None,
        };
    }
    row
}

fn beneath(conn: &Connection, item: &str, table: &str, id: &str) -> Result<Option<Option<Held>>> {
    let row: Option<Stored> = conn
        .prepare_cached(
            "SELECT body, withheld, updated_at, version FROM rows_beneath
              WHERE item_id = ?1 AND name = ?2 AND id = ?3",
        )?
        .query_row(params![item, table, id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .optional()?;
    row.map(unstored).transpose()
}

/// A row the server held, as the copy keeps it.
pub(crate) struct ServerRow {
    pub(crate) values: Map<String, Value>,
    pub(crate) withheld: bool,
    pub(crate) version: Option<i64>,
}

/// The row the server held beneath this device's laid writes: `None` where the copy knows nothing of it, `Some(None)` where the server holds none.
pub(crate) fn server_held(
    conn: &Connection,
    item: &str,
    table: &str,
    id: &str,
) -> Result<Option<Option<ServerRow>>> {
    let shown = |held: Held| ServerRow {
        withheld: !held.withheld.is_empty(),
        values: held.values,
        version: held.version,
    };
    Ok(match beneath(conn, item, table, id)? {
        Some(under) => Some(under.map(shown)),
        None => held_row(conn, item, table, id)?.map(|held| Some(shown(held))),
    })
}

/// The row as the copy shows it, and whether a value of it is withheld.
pub(crate) fn shown_row(
    conn: &Connection,
    item: &str,
    table: &str,
    id: &str,
) -> Result<Option<(Map<String, Value>, bool)>> {
    Ok(held_row(conn, item, table, id)?.map(|held| (held.values, !held.withheld.is_empty())))
}

/// A body of `None` is a row that is not there.
type Stored = (Option<String>, Option<String>, Option<String>, Option<i64>);

fn stored(row: Option<&Held>) -> Result<Stored> {
    Ok(match row {
        Some(row) => (
            Some(number::object(&row.values)),
            (!row.withheld.is_empty())
                .then(|| serde_json::to_string(&row.withheld))
                .transpose()?,
            Some(row.updated_at.clone()),
            row.version,
        ),
        None => (None, None, None, None),
    })
}

fn unstored((body, withheld, updated_at, version): Stored) -> Result<Option<Held>> {
    body.map(|body| {
        read_held(
            &body,
            withheld.as_deref(),
            updated_at.unwrap_or_default(),
            version,
        )
    })
    .transpose()
}

fn set_beneath(
    conn: &Connection,
    item: &str,
    table: &str,
    id: &str,
    row: Option<&Held>,
) -> Result<()> {
    let (body, withheld, updated_at, version) = stored(row)?;
    conn.prepare_cached(
        "INSERT INTO rows_beneath (item_id, name, id, body, withheld, updated_at, version)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (item_id, name, id) DO UPDATE SET
           body = excluded.body, withheld = excluded.withheld, updated_at = excluded.updated_at,
           version = excluded.version",
    )?
    .execute(params![
        item, table, id, body, withheld, updated_at, version
    ])?;
    Ok(())
}

fn hold(conn: &Connection, item: &str, table: &str, id: &str, row: Option<&Held>) -> Result<()> {
    match row {
        Some(row) => {
            tables::hold_row(
                conn,
                item,
                table,
                id,
                &tables::RowState {
                    values: &row.values,
                    withheld: &row.withheld,
                    updated_at: &row.updated_at,
                    version: row.version,
                },
            )?;
        }
        None => {
            tables::delete_row(conn, item, table, id)?;
        }
    }
    Ok(())
}

fn lay(conn: &Connection, item: &str, table: &str, id: &str) -> Result<()> {
    let laid = laid_over(conn, item, table, id)?;
    let under = beneath(conn, item, table, id)?;
    if laid.is_empty() {
        if let Some(under) = under {
            hold(conn, item, table, id, under.as_ref())?;
            conn.execute_cached(
                "DELETE FROM rows_beneath WHERE item_id = ?1 AND name = ?2 AND id = ?3",
                params![item, table, id],
            )?;
        }
        return Ok(());
    }
    let under = match under {
        Some(under) => under,
        None => {
            let server = held_row(conn, item, table, id)?;
            set_beneath(conn, item, table, id, server.as_ref())?;
            server
        }
    };
    let shown = laid.iter().fold(under, |row, laid| lay_one(row, laid, id));
    hold(conn, item, table, id, shown.as_ref())
}

fn laid_ids(conn: &Connection, item: &str, table: &str) -> Result<Vec<String>> {
    let mut query =
        conn.prepare_cached("SELECT DISTINCT id FROM rows_laid WHERE item_id = ?1 AND name = ?2")?;
    let rows = query.query_map(params![item, table], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn lay_table(conn: &Connection, item: &str, table: &str) -> Result<()> {
    for id in laid_ids(conn, item, table)? {
        lay(conn, item, table, &id)?;
    }
    Ok(())
}

pub(crate) fn laid_or_beneath(conn: &Connection, item: &str, table: &str) -> Result<Vec<String>> {
    let mut query = conn.prepare_cached(
        "SELECT id FROM rows_laid WHERE item_id = ?1 AND name = ?2
         UNION SELECT id FROM rows_beneath WHERE item_id = ?1 AND name = ?2",
    )?;
    let rows = query.query_map(params![item, table], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The row as the server last said it was: beneath the writes laid over it, with each the server took laid back on.
fn as_answered(conn: &Connection, item: &str, table: &str, id: &str) -> Result<Option<Held>> {
    let under = match beneath(conn, item, table, id)? {
        Some(under) => under,
        None => held_row(conn, item, table, id)?,
    };
    let mut query = conn.prepare_cached(
        "SELECT seq, ops, at, version, previous FROM rows_laid
          WHERE item_id = ?1 AND name = ?2 AND id = ?3 AND batch IS NOT NULL
          ORDER BY seq",
    )?;
    let taken = query
        .query_map(params![item, table, id], stored_laid)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut row = under;
    for laid in taken {
        row = lay_one(row, &read_laid(laid)?, id);
    }
    Ok(row)
}

pub(crate) fn answered_version(
    conn: &Connection,
    item: &str,
    table: &str,
    id: &str,
) -> Result<Option<i64>> {
    Ok(as_answered(conn, item, table, id)?.and_then(|row| row.version))
}

pub(crate) fn forget_taken(conn: &Connection, item: &str, table: &str, id: &str) -> Result<()> {
    conn.execute_cached(
        "DELETE FROM rows_laid
          WHERE item_id = ?1 AND name = ?2 AND id = ?3 AND batch IS NOT NULL",
        params![item, table, id],
    )?;
    Ok(())
}

/// `(body, withheld, updated_at)` of the row as the server last said it was.
pub(crate) fn answered(
    conn: &Connection,
    item: &str,
    table: &str,
    id: &str,
) -> Result<Option<RowText>> {
    as_answered(conn, item, table, id)?
        .map(|row| text_of(&row))
        .transpose()
}

pub(crate) type RowText = (String, Option<String>, String);

pub(crate) fn laid_on(
    row: Option<RowText>,
    ops: &[Op],
    id: &str,
    at: Option<&str>,
) -> Result<Option<RowText>> {
    let row = row
        .map(|(body, withheld, updated_at)| read_held(&body, withheld.as_deref(), updated_at, None))
        .transpose()?;
    let at = at
        .map(str::to_string)
        .or_else(|| row.as_ref().map(|row| row.updated_at.clone()))
        .unwrap_or_default();
    apply(row, ops, id, &at)
        .map(|row| text_of(&row))
        .transpose()
}

fn text_of(row: &Held) -> Result<RowText> {
    Ok((
        number::object(&row.values),
        (!row.withheld.is_empty())
            .then(|| serde_json::to_string(&row.withheld))
            .transpose()?,
        row.updated_at.clone(),
    ))
}

pub(crate) fn unanswered_ops(
    conn: &Connection,
    item: &str,
    table: &str,
    id: &str,
) -> Result<Vec<Op>> {
    let mut query = conn.prepare_cached(&format!(
        "SELECT l.ops FROM rows_laid l JOIN queue q ON q.id = l.write_id
          WHERE l.item_id = ?1 AND l.name = ?2 AND l.id = ?3 AND l.batch IS NULL
            AND {UNANSWERED} AND q.reason IS NOT ?4
          ORDER BY l.seq"
    ))?;
    // A kept write the server refused as changed since waits for the person, with nothing of it taken.
    let kept = crate::model::BlockedReason::ServerRestored.as_str();
    let laid = query
        .query_map(params![item, table, id, kept], |row| {
            row.get::<_, String>(0)
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut ops = Vec::new();
    for laid in laid {
        ops.extend(queued_ops(
            &json!({ "operations": serde_json::from_str::<Value>(&laid)? }),
        )?);
    }
    Ok(ops)
}

/// The most a kept write carries, so the drain can join it to no other and
/// still send it whole.
const KEPT_BYTES: usize = crate::http::REQUEST_LIMIT / 2;

/// Queues `ops` as writes blocked `server_restored` (`device/restored-rows-kept`): sent before every unsent row write to the table. A write that follows one only orders behind it, so withdrawing a kept write refuses none.
pub(crate) fn keep(conn: &Connection, item: &str, table: &str, ops: &[Op]) -> Result<Vec<String>> {
    if ops.is_empty() {
        return Ok(Vec::new());
    }
    let mut chunks: Vec<Vec<Op>> = Vec::new();
    let mut bytes = 0;
    for op in ops {
        let size = op.printed().to_string().len();
        match chunks.last_mut() {
            Some(chunk) if chunk.len() < rows::MAX_OPERATIONS && bytes + size <= KEPT_BYTES => {
                chunk.push(op.clone());
                bytes += size;
            }
            _ => {
                chunks.push(vec![op.clone()]);
                bytes = size;
            }
        }
    }
    let waiting = format!(
        "kind IN ('{}', '{}') AND item_id = ?1 AND row_table = ?2
         AND (verdict IS NULL OR verdict IN ('{}', '{}'))",
        WriteKind::WriteRows.as_str(),
        WriteKind::UndoRows.as_str(),
        Verdict::Blocked.as_str(),
        Verdict::Dead.as_str(),
    );
    // A write already sent cannot be held back, so the kept ones follow it.
    let mut ahead: Option<String> = conn
        .query_row_cached(
            &format!("SELECT id FROM queue WHERE {waiting} AND sent = 1 ORDER BY seq DESC LIMIT 1"),
            params![item, table],
            |row| row.get(0),
        )
        .optional()?;
    let heads: Vec<String> = {
        let mut query = conn.prepare_cached(&format!(
            "SELECT id FROM queue AS w WHERE {waiting} AND sent = 0
               AND NOT EXISTS (SELECT 1 FROM queue AS a
                                WHERE a.id = w.follows AND a.sent = 0 AND a.item_id = w.item_id
                                  AND a.row_table = w.row_table AND a.kind IN ('{}', '{}')
                                  AND (a.verdict IS NULL OR a.verdict IN ('{}', '{}')))",
            WriteKind::WriteRows.as_str(),
            WriteKind::UndoRows.as_str(),
            Verdict::Blocked.as_str(),
            Verdict::Dead.as_str(),
        ))?;
        let rows = query.query_map(params![item, table], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let behind: Vec<String> = {
        let mut query = conn.prepare_cached(&format!(
            "SELECT id FROM queue WHERE {waiting} AND sent = 0 ORDER BY seq"
        ))?;
        let rows = query.query_map(params![item, table], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let lowest: Option<i64> = conn.query_row_cached(
        "SELECT MIN(seq) FROM rows_laid WHERE item_id = ?1 AND name = ?2",
        params![item, table],
        |row| row.get(0),
    )?;
    let depends_on = store::untaken_creates_for_item(conn, item)?;
    let count = chunks.len() as i64;
    let mut kept = Vec::with_capacity(chunks.len());
    for (at, chunk) in (0_i64..).zip(&chunks) {
        let payload = json!({ "operations": chunk.iter().map(Op::printed).collect::<Vec<_>>() });
        let queued = store::enqueue(
            conn,
            &store::NewWrite {
                kind: WriteKind::WriteRows,
                item_id: Some(item),
                to_id: None,
                edge_id: None,
                namespace: None,
                tag: None,
                blob: None,
                base_version: None,
                payload: &number::json(&payload),
                depends_on: &depends_on,
            },
        )?;
        conn.execute_cached(
            "UPDATE queue SET row_table = ?2, follows = ?3 WHERE id = ?1",
            params![queued.id, table, ahead],
        )?;
        let seq = match lowest {
            Some(lowest) => lowest - count + at,
            None => {
                conn.query_row_cached("SELECT seq FROM queue WHERE id = ?1", [&queued.id], |row| {
                    row.get(0)
                })?
            }
        };
        record_laid(conn, &queued.id, seq, item, table, chunk, &queued.queued_at)?;
        store::record_verdict(
            conn,
            &queued.id,
            &store::Answered {
                verdict: Verdict::Blocked,
                reason: Some(crate::model::BlockedReason::ServerRestored.as_str()),
                answer: None,
                conflicted_copy_id: None,
            },
        )?;
        ahead = Some(queued.id.clone());
        kept.push(queued.id);
    }
    for head in heads {
        conn.execute_cached(
            "UPDATE queue SET follows = ?2 WHERE id = ?1",
            params![head, ahead],
        )?;
    }
    put_ahead(conn, &kept, &behind)?;
    Ok(kept)
}

/// Replaces a kept write's operations, laying what it now sends in the copy.
pub(crate) fn reshape(conn: &Connection, write: &QueuedWrite, ops: &[Op]) -> Result<()> {
    if queued_ops(&write.body)? == ops {
        return Ok(());
    }
    let (Some(item), Some(table)) = (write.item_id.as_deref(), write.table.as_deref()) else {
        return Ok(());
    };
    let payload = json!({ "operations": ops.iter().map(Op::printed).collect::<Vec<_>>() });
    store::set_payload(conn, &write.id, &number::json(&payload))?;
    // A kept write is laid beneath the writes queued before it, not at its own `seq`.
    let (seq, at): (i64, String) = match conn
        .query_row_cached(
            "SELECT seq, at FROM rows_laid WHERE write_id = ?1 AND batch IS NULL LIMIT 1",
            [&write.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
    {
        Some(laid) => laid,
        None => conn.query_row_cached(
            "SELECT seq, queued_at FROM queue WHERE id = ?1",
            [&write.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?,
    };
    conn.execute_cached(
        "INSERT OR IGNORE INTO rows_dirty (item_id, name, id)
         SELECT item_id, name, id FROM rows_laid WHERE write_id = ?1 AND batch IS NULL",
        [&write.id],
    )?;
    conn.execute_cached(
        "DELETE FROM rows_laid WHERE write_id = ?1 AND batch IS NULL",
        [&write.id],
    )?;
    for id in record_laid(conn, &write.id, seq, item, table, ops, &at)? {
        conn.execute_cached(
            "INSERT OR IGNORE INTO rows_dirty (item_id, name, id) VALUES (?1, ?2, ?3)",
            params![item, table, id],
        )?;
    }
    Ok(())
}

/// A drain walks the queue in `seq` order and sends the row writes behind one it sends in the same request.
fn put_ahead(conn: &Connection, kept: &[String], behind: &[String]) -> Result<()> {
    if behind.is_empty() {
        return Ok(());
    }
    let order: Vec<&String> = kept.iter().chain(behind).collect();
    let mut places = Vec::with_capacity(order.len());
    for id in &order {
        let seq: i64 =
            conn.query_row_cached("SELECT seq FROM queue WHERE id = ?1", [id], |row| {
                row.get(0)
            })?;
        places.push(seq);
    }
    places.sort_unstable();
    // Out of the way first, as `seq` is the key and every place is taken.
    for id in &order {
        conn.execute_cached("UPDATE queue SET seq = -seq WHERE id = ?1", [id])?;
    }
    for (at, (id, seq)) in order.iter().zip(places).enumerate() {
        conn.execute_cached("UPDATE queue SET seq = ?2 WHERE id = ?1", params![id, seq])?;
        // `clashes` reads a write's own operations by this place. The kept
        // writes stay laid beneath every write to the table.
        if at >= kept.len() {
            conn.execute_cached(
                "UPDATE rows_laid SET seq = ?2 WHERE write_id = ?1",
                params![id, seq],
            )?;
        }
    }
    Ok(())
}

pub(crate) fn flush(conn: &Connection) -> Result<()> {
    let dirty: Vec<(String, String, String)> = {
        let mut query = conn.prepare_cached("SELECT item_id, name, id FROM rows_dirty")?;
        let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    if dirty.is_empty() {
        return Ok(());
    }
    conn.execute_cached("DELETE FROM rows_dirty", [])?;
    let mut tables_laid = BTreeSet::new();
    for (item, table, id) in &dirty {
        if whole(conn, item, table)? {
            lay(conn, item, table, id)?;
            tables_laid.insert((item, table));
        }
    }
    for (item, table) in tables_laid {
        tables::past_cap(conn, item, table)?;
    }
    Ok(())
}

/// Beneath the writes laid over the row, where any are (`device/table-write-over-server`).
pub(crate) fn take_server_row(
    conn: &Connection,
    item: &str,
    table: &str,
    id: &str,
    row: Option<tables::RowState<'_>>,
) -> Result<bool> {
    let named = conn
        .prepare_cached(
            "SELECT 1 FROM rows_laid WHERE item_id = ?1 AND name = ?2 AND id = ?3 LIMIT 1",
        )?
        .query_row(params![item, table, id], |_| Ok(()))
        .optional()?
        .is_some();
    if named && whole(conn, item, table)? {
        let row = row.map(|row| {
            let mut values = row.values.clone();
            for column in row.withheld {
                values.shift_remove(column);
            }
            Held {
                values,
                withheld: row.withheld.to_vec(),
                updated_at: row.updated_at.to_string(),
                version: row.version,
            }
        });
        set_beneath(conn, item, table, id, row.as_ref())?;
        lay(conn, item, table, id)?;
        return Ok(true);
    }
    match row {
        Some(row) => tables::hold_row(conn, item, table, id, &row),
        None => tables::delete_row(conn, item, table, id),
    }
}

/// A fill after this reads the batches taken before it, so none is waited for.
pub(crate) fn forget_table(conn: &Connection, item: &str, table: &str) -> Result<()> {
    conn.execute_cached(
        "DELETE FROM rows_beneath WHERE item_id = ?1 AND name = ?2",
        params![item, table],
    )?;
    conn.execute_cached(
        "DELETE FROM rows_laid WHERE item_id = ?1 AND name = ?2 AND batch IS NOT NULL",
        params![item, table],
    )?;
    conn.execute_cached(
        "DELETE FROM rows_seen WHERE item_id = ?1 AND name = ?2",
        params![item, table],
    )?;
    conn.execute_cached(
        "DELETE FROM rows_seen_beneath WHERE item_id = ?1 AND name = ?2",
        params![item, table],
    )?;
    Ok(())
}

pub(crate) fn forget_item(conn: &Connection, item: &str) -> Result<()> {
    conn.execute_cached("DELETE FROM rows_beneath WHERE item_id = ?1", [item])?;
    conn.execute_cached(
        "DELETE FROM rows_laid WHERE item_id = ?1 AND batch IS NOT NULL",
        [item],
    )?;
    conn.execute_cached("DELETE FROM rows_seen WHERE item_id = ?1", [item])?;
    conn.execute_cached("DELETE FROM rows_seen_beneath WHERE item_id = ?1", [item])?;
    Ok(())
}

pub(crate) fn forget_all(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "DELETE FROM rows_beneath; DELETE FROM rows_seen; DELETE FROM rows_seen_beneath;
         DELETE FROM rows_laid WHERE batch IS NOT NULL;",
    )?;
    Ok(())
}

/// Sent, with no answer recorded; the `queue_rows_seen_*` triggers test the same.
pub(crate) const UNANSWERED: &str =
    "q.sent = 1 AND (q.verdict IS NULL OR q.verdict IN ('blocked', 'dead'))";

/// Each up to `MAX_ROW_BYTES`; past it a row's oldest state goes, unjudged.
pub(crate) const ROW_STATES_KEPT: i64 = 8;

/// The answer may identify this event as the write's own batch.
pub(crate) fn before_batch<'a>(
    conn: &Connection,
    item: &str,
    table: &str,
    batch: &str,
    ids: impl IntoIterator<Item = &'a str>,
) -> Result<()> {
    let known = conn
        .prepare_cached("SELECT 1 FROM rows_laid WHERE batch = ?1 LIMIT 1")?
        .query_row([batch], |_| Ok(()))
        .optional()?
        .is_some();
    if known || !whole(conn, item, table)? {
        return Ok(());
    }
    for id in ids {
        let sent = conn
            .prepare_cached(&format!(
                "SELECT 1 FROM rows_laid l JOIN queue q ON q.id = l.write_id
                  WHERE l.item_id = ?1 AND l.name = ?2 AND l.id = ?3 AND l.batch IS NULL
                    AND q.kind = ?4 AND {UNANSWERED}
                  LIMIT 1"
            ))?
            .query_row(
                params![item, table, id, WriteKind::WriteRows.as_str()],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !sent {
            continue;
        }
        let under = match beneath(conn, item, table, id)? {
            Some(under) => under,
            None => held_row(conn, item, table, id)?,
        };
        let (body, withheld, updated_at, _) = stored(under.as_ref())?;
        let kept = conn
            .prepare_cached(
                "INSERT OR IGNORE INTO rows_seen_beneath
                   (batch, id, item_id, name, body, withheld, updated_at, seq)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7,
                   (SELECT COALESCE(MAX(seq), 0) + 1 FROM rows_seen_beneath
                     WHERE item_id = ?3 AND name = ?4 AND id = ?2))",
            )?
            .execute(params![batch, id, item, table, body, withheld, updated_at])?;
        if kept > 0 {
            conn.prepare_cached(
                "DELETE FROM rows_seen_beneath
                  WHERE item_id = ?1 AND name = ?2 AND id = ?3
                    AND seq <= (SELECT MAX(seq) FROM rows_seen_beneath
                                 WHERE item_id = ?1 AND name = ?2 AND id = ?3) - ?4",
            )?
            .execute(params![item, table, id, ROW_STATES_KEPT])?;
        }
    }
    Ok(())
}

fn take_seen_beneath(conn: &Connection, batch: &str) -> Result<BTreeMap<String, Option<Held>>> {
    let mut query = conn.prepare_cached(
        "DELETE FROM rows_seen_beneath WHERE batch = ?1
         RETURNING id, body, withheld, updated_at",
    )?;
    let rows = query.query_map([batch], |row| {
        Ok((
            row.get::<_, String>(0)?,
            // Kept to judge conflicts by values, so no version.
            (row.get(1)?, row.get(2)?, row.get(3)?, None),
        ))
    })?;
    let mut kept = BTreeMap::new();
    for row in rows {
        let (id, row) = row?;
        kept.insert(id, unstored(row)?);
    }
    Ok(kept)
}

pub(crate) fn seen_first(conn: &Connection, item: &str, table: &str, batch: &str) -> Result<()> {
    let waiting = conn
        .prepare_cached(&format!(
            "SELECT 1 FROM queue q WHERE q.kind = ?1 AND q.item_id = ?2 AND q.row_table = ?3
               AND {UNANSWERED} LIMIT 1"
        ))?
        .query_row(params![WriteKind::WriteRows.as_str(), item, table], |_| {
            Ok(())
        })
        .optional()?
        .is_some();
    if waiting {
        conn.execute_cached(
            "INSERT OR IGNORE INTO rows_seen (batch, item_id, name) VALUES (?1, ?2, ?3)",
            params![batch, item, table],
        )?;
    }
    Ok(())
}

/// A batch no laid write names is kept while a sent write awaits its answer.
pub(crate) fn applied_batch(conn: &Connection, item: &str, table: &str, batch: &str) -> Result<()> {
    match release_batch(conn, item, table, batch)? {
        true => Ok(()),
        false => seen_first(conn, item, table, batch),
    }
}

/// Takes a batch off the rows it was laid on, which hold it and what came after; answers whether it was laid on any.
pub(crate) fn release_batch(
    conn: &Connection,
    item: &str,
    table: &str,
    batch: &str,
) -> Result<bool> {
    let released: BTreeSet<String> = {
        let mut query = conn.prepare_cached(
            "DELETE FROM rows_laid WHERE batch = ?1 AND item_id = ?2 AND name = ?3 RETURNING id",
        )?;
        let rows = query.query_map(params![batch, item, table], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    // A table still filling takes the server's rows as they come.
    if whole(conn, item, table)? {
        for id in &released {
            lay(conn, item, table, id)?;
        }
    }
    Ok(!released.is_empty())
}

/// Counts the writes this process changed in place, under the queue number they had: a write that takes a new key, or a body decided as it is sent. No flush has covered the change.
static CHANGED_IN_PLACE: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn changed_in_place() -> usize {
    CHANGED_IN_PLACE.load(Ordering::SeqCst)
}

pub(crate) fn note_changed_in_place() {
    CHANGED_IN_PLACE.fetch_add(1, Ordering::SeqCst);
}

/// Kept so a late answer under the spent key is not read as the next one's.
pub(crate) fn spend_key(conn: &Connection, id: &str) -> Result<()> {
    let (key, spent): (String, Option<String>) = conn.query_row_cached(
        "SELECT idempotency_key, spent_keys FROM queue WHERE id = ?1",
        [id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let mut keys: Vec<String> = match spent {
        Some(json) => serde_json::from_str(&json)?,
        None => Vec::new(),
    };
    keys.push(key);
    conn.execute_cached(
        "UPDATE queue SET spent_keys = ?2, idempotency_key = ?3,
                unanswered_sent_at = NULL, claim_anchor = NULL
          WHERE id = ?1",
        params![
            id,
            serde_json::to_string(&keys)?,
            Uuid::now_v7().to_string()
        ],
    )?;
    note_changed_in_place();
    Ok(())
}

pub(crate) fn batch_of(conn: &Connection, id: &str) -> Result<Vec<String>> {
    let Some(lead) = conn
        .query_row_cached(
            "SELECT COALESCE(batched_with, id) FROM queue WHERE id = ?1 AND kind = ?2",
            params![id, WriteKind::WriteRows.as_str()],
            |row| row.get::<_, String>(0),
        )
        .optional()?
    else {
        return Ok(vec![id.to_string()]);
    };
    let mut query =
        conn.prepare_cached("SELECT id FROM queue WHERE batched_with = ?1 ORDER BY seq ASC")?;
    let members = query
        .query_map([&lead], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(std::iter::once(lead).chain(members).collect())
}

/// Every write sent in the request with `id` leaves its batch, unsent: only
/// for an answer that proves the server holding the copy's items took none of it.
pub(crate) fn leave_unsent(conn: &Connection, id: &str) -> Result<()> {
    for write in batch_of(conn, id)? {
        conn.execute_cached(
            "UPDATE queue SET batched_with = NULL WHERE id = ?1",
            [&write],
        )?;
        store::mark_unsent(conn, &write)?;
    }
    Ok(())
}

/// A row the server answers once a write may have reached it can hold that
/// write already, so it says nothing of what the write replaced.
pub(crate) fn unjudge(conn: &Connection, item: &str, table: &str, row: Option<&str>) -> Result<()> {
    let judged: Vec<(String, String)> = {
        let mut query = conn.prepare_cached(
            "SELECT id, read FROM queue
              WHERE item_id = ?1 AND row_table = ?2 AND kind = ?3 AND read IS NOT NULL
                AND last_sent_seq IS NOT NULL AND (verdict IS NULL OR verdict IN (?4, ?5))",
        )?;
        let rows = query.query_map(
            params![
                item,
                table,
                WriteKind::WriteRows.as_str(),
                Verdict::Blocked.as_str(),
                Verdict::Dead.as_str()
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for (id, read) in judged {
        let kept = match row {
            None => None,
            Some(row) => {
                let mut read: Value = serde_json::from_str(&read)?;
                let Some(rows) = read.get_mut("rows").and_then(Value::as_object_mut) else {
                    continue;
                };
                if rows.remove(row).is_none() {
                    continue;
                }
                let left = !rows.is_empty();
                left.then(|| number::json(&read))
            }
        };
        conn.execute_cached(
            "UPDATE queue SET read = ?2 WHERE id = ?1",
            params![id, kept],
        )?;
    }
    Ok(())
}

pub(crate) struct Taken<'a> {
    pub write: &'a QueuedWrite,
    pub results: &'a [Value],
}

pub(crate) fn taken(
    conn: &Connection,
    item: &str,
    table: &str,
    batch: Option<&str>,
    writes: &[Taken<'_>],
) -> Result<Vec<Vec<RowConflict>>> {
    let seen = match batch {
        Some(batch) => conn.execute_cached("DELETE FROM rows_seen WHERE batch = ?1", [batch])? > 0,
        None => false,
    };
    // Applied first, the batch's own event left beneath what the batch made.
    let replaced = match batch {
        Some(batch) if seen => Some(take_seen_beneath(conn, batch)?),
        _ => None,
    };
    let laid = whole(conn, item, table)?;
    // Kept until its event too, so rows set aside while the table fills hold it.
    let filling = tables::state(conn, item, table)?.as_deref() == Some(tables::FILLING);
    let mut written = Vec::with_capacity(writes.len());
    let mut conflicts = Vec::with_capacity(writes.len());
    for taken in writes {
        let ops = queued_ops(&taken.write.body)?;
        conflicts.push(if laid {
            clashes(conn, item, table, taken.write, &ops, replaced.as_ref())?
        } else {
            Vec::new()
        });
        written.push(ops);
    }
    let mut changed: BTreeSet<&str> = BTreeSet::new();
    for taken in writes {
        for result in taken.results {
            let outcome = result.get("outcome").and_then(Value::as_str);
            if !matches!(outcome, Some("unchanged" | "absent"))
                && let Some(id) = result.get("id").and_then(Value::as_str)
            {
                changed.insert(id);
            }
        }
    }
    let kept_whole = writes.iter().all(|taken| !taken.results.is_empty());
    let made = made_by(writes, &written);
    for (taken, ops) in writes.iter().zip(&written) {
        let write = taken.write;
        let ids: BTreeSet<&str> = ops.iter().map(Op::id).collect();
        for id in ids {
            let waits = (laid || filling) && kept_whole && changed.contains(id) && !seen;
            let left_at = made.get(id).copied();
            if laid && kept_whole && !changed.contains(id) {
                let under = beneath(conn, item, table, id)?.flatten();
                let at = under.as_ref().map(|row| row.updated_at.clone());
                let left = apply(under, ops, id, &write.queued_at).map(|mut row| {
                    if let Some(at) = at {
                        row.updated_at = at;
                    }
                    row
                });
                let left = advance(left, ops, id, left_at);
                set_beneath(conn, item, table, id, left.as_ref())?;
            }
            match (waits, batch) {
                (true, Some(batch)) => conn.execute_cached(
                    "UPDATE rows_laid SET batch = ?3, version = ?4, previous = ?5
                      WHERE write_id = ?1 AND id = ?2",
                    params![
                        write.id,
                        id,
                        batch,
                        left_at.map(|made| made.version),
                        left_at.and_then(|made| made.previous)
                    ],
                )?,
                _ => conn.execute_cached(
                    "DELETE FROM rows_laid WHERE write_id = ?1 AND id = ?2",
                    params![write.id, id],
                )?,
            };
            if laid {
                lay(conn, item, table, id)?;
            }
        }
    }
    carry_to_deletes(conn, item, table, writes, &written, &made)?;
    Ok(conflicts)
}

/// Each row the batch left, with the version its answer said it made and replaced.
fn made_by<'a>(writes: &[Taken<'_>], written: &'a [Vec<Op>]) -> BTreeMap<&'a str, Made> {
    let mut made = BTreeMap::new();
    for (taken, ops) in writes.iter().zip(written) {
        for (op, result) in ops.iter().zip(taken.results) {
            match result.get("version").and_then(Value::as_i64) {
                Some(version) => made.insert(
                    op.id(),
                    Made {
                        version,
                        previous: result.get("previous_version").and_then(Value::as_i64),
                    },
                ),
                // A delete leaves no row.
                None => made.remove(op.id()),
            };
        }
    }
    made
}

/// A delete queued after the batch was made against rows the batch has since written, so it names what the batch made where it stands on it. Only an unsent write changes: a sent one goes again as it went.
fn carry_to_deletes(
    conn: &Connection,
    item: &str,
    table: &str,
    writes: &[Taken<'_>],
    written: &[Vec<Op>],
    made: &BTreeMap<&str, Made>,
) -> Result<()> {
    if made.is_empty() {
        return Ok(());
    }
    let mut after = 0;
    for taken in writes {
        let seq: i64 = conn.query_row_cached(
            "SELECT seq FROM queue WHERE id = ?1",
            [&taken.write.id],
            |row| row.get(0),
        )?;
        after = after.max(seq);
    }
    let later: Vec<(String, String)> = conn
        .prepare_cached(
            "SELECT id, payload FROM queue
              WHERE kind = ?1 AND item_id = ?2 AND row_table = ?3 AND seq > ?4 AND sent = 0",
        )?
        .query_map(
            params![WriteKind::WriteRows.as_str(), item, table, after],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?
        .collect::<rusqlite::Result<_>>()?;
    for (write, payload) in later {
        let mut ops = queued_ops(&serde_json::from_str(&payload)?)?;
        let mut moved = false;
        for op in &mut ops {
            let Op::Delete { id, version } = op else {
                continue;
            };
            let Some(made) = made.get(id.as_str()) else {
                continue;
            };
            let put = written.iter().any(|ops| puts(ops, id));
            if made.follows(put, *version) && *version != Some(made.version) {
                *version = Some(made.version);
                moved = true;
            }
        }
        if moved {
            let payload = json!({ "operations": ops.iter().map(Op::printed).collect::<Vec<_>>() });
            conn.execute_cached(
                "UPDATE queue SET payload = ?2 WHERE id = ?1",
                params![write, number::json(&payload)],
            )?;
        }
    }
    Ok(())
}

/// Null means no value; outer `None` means no operation sets the column.
fn sets<'a>(ops: &'a [Op], id: &str, column: &str) -> Option<Option<&'a Value>> {
    ops.iter()
        .rev()
        .filter(|op| op.id() == id)
        .find_map(|op| match op {
            Op::Delete { .. } => Some(None),
            Op::Put { values, .. } => Some(values.get(column).filter(|value| !value.is_null())),
            Op::Patch { values, .. } => values
                .get(column)
                .map(|value| (!value.is_null()).then_some(value)),
        })
}

fn same_number(left: Option<&Value>, right: Option<&Value>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => number::same_value(left, right),
        (None, None) => true,
        _ => false,
    }
}

/// Event-first answers are judged against the rows the batch replaced.
fn clashes(
    conn: &Connection,
    item: &str,
    table: &str,
    write: &QueuedWrite,
    ops: &[Op],
    replaced: Option<&BTreeMap<String, Option<Held>>>,
) -> Result<Vec<RowConflict>> {
    let Some(read) = store::read_of(conn, &write.id)?
        .and_then(|read| serde_json::from_str::<Value>(&read).ok())
        .and_then(|read| read.get("rows").and_then(Value::as_object).cloned())
    else {
        return Ok(Vec::new());
    };
    let seq: i64 =
        conn.query_row_cached("SELECT seq FROM queue WHERE id = ?1", [&write.id], |row| {
            row.get(0)
        })?;
    let mut clashed = Vec::new();
    let mut judged = BTreeSet::new();
    for op in ops {
        let id = op.id();
        if !judged.insert(id) {
            continue;
        }
        let Some(shown) = read.get(id) else { continue };
        let shown = shown.as_object().cloned();
        let under = match replaced {
            None => beneath(conn, item, table, id)?.flatten(),
            Some(replaced) => match replaced.get(id) {
                Some(row) => row.clone(),
                None => continue,
            },
        };
        let before = laid_over(conn, item, table, id)?
            .into_iter()
            .filter(|laid| laid.seq < seq)
            .fold(under, |row, laid| apply(row, &laid.ops, id, &laid.at));
        let server = before.as_ref().map(|row| &row.values);
        let mut columns: BTreeMap<&str, ()> = BTreeMap::new();
        for written in ops.iter().filter(|written| written.id() == id) {
            match written {
                Op::Patch { values, .. } => {
                    for column in values.keys() {
                        columns.insert(column, ());
                    }
                }
                Op::Put { .. } | Op::Delete { .. } => {
                    for held in [server, shown.as_ref()].into_iter().flatten() {
                        for column in held.keys() {
                            columns.insert(column, ());
                        }
                    }
                }
            }
        }
        let withheld = before
            .as_ref()
            .map(|row| row.withheld.clone())
            .unwrap_or_default();
        for column in columns.keys() {
            if withheld.iter().any(|held| held == column) {
                continue;
            }
            let was = server.and_then(|values| values.get(*column));
            let saw = shown.as_ref().and_then(|values| values.get(*column));
            let moved = !same_number(was, saw);
            let set_by_write = sets(ops, id, column).is_some_and(|set| same_number(set, was));
            if moved && !set_by_write {
                clashed.push(RowConflict {
                    row: id.to_string(),
                    column: (*column).to_string(),
                });
            }
        }
    }
    Ok(clashed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    #[test]
    fn a_patch_of_a_row_gone_leaves_it_gone_and_a_put_keeps_what_is_withheld() {
        let id = "01a1b75e-2d9d-775a-930a-6b3d1207edae";
        let held = Held {
            values: values(json!({ "count": 1 })),
            withheld: vec!["ref".into()],
            updated_at: "then".into(),
            version: Some(3),
        };
        let patched = apply(
            None,
            &[Op::Patch {
                id: id.into(),
                values: values(json!({ "count": 2 })),
            }],
            id,
            "now",
        );
        assert_eq!(patched, None);
        let put = apply(
            Some(held),
            &[
                Op::Put {
                    id: id.into(),
                    values: values(json!({ "count": 3, "note": null })),
                },
                Op::Patch {
                    id: id.into(),
                    values: values(json!({ "note": "a" })),
                },
            ],
            id,
            "now",
        )
        .unwrap();
        assert_eq!(put.values, values(json!({ "count": 3, "note": "a" })));
        assert_eq!(put.withheld, vec!["ref".to_string()]);
        assert_eq!(put.updated_at, "now");
    }

    #[test]
    fn a_patch_that_clears_a_value_keeps_the_others_in_their_order() {
        let id = "01a1b75e-2d9d-775a-930a-6b3d1207edae";
        let held = Held {
            values: values(json!({ "a": 1, "b": 2, "c": 3 })),
            withheld: Vec::new(),
            updated_at: "then".into(),
            version: Some(1),
        };
        let patch = Op::Patch {
            id: id.into(),
            values: values(json!({ "a": null })),
        };
        let patched = apply(Some(held), &[patch], id, "now").unwrap();
        assert!(patched.values.keys().eq(["b", "c"]));
    }

    #[test]
    fn a_put_naming_no_id_is_given_one_and_a_bad_operation_is_named() {
        let ops = operations(&[json!({ "op": "put", "values": {} })]).unwrap();
        assert!(marfa_rules::validation::id("id", ops[0].id()).is_ok());
        let refused = operations(&[
            json!({ "op": "put", "values": {} }),
            json!({ "op": "delete", "id": ops[0].id(), "values": {} }),
        ])
        .unwrap_err();
        assert!(
            refused.to_string().contains("operations.1.values"),
            "{refused}"
        );
    }
    #[test]
    fn a_whole_number_a_float_would_change_is_refused_naming_the_operation_and_the_column() {
        let columns = values(json!({
            "amount": { "type": "number" },
            "count": { "type": "integer" },
            "memo": { "type": "string" },
        }));
        for (sent, named, digits) in [
            (
                json!({ "amount": 9_007_199_254_740_993_i64 }),
                "operations.4.values.amount",
                "9007199254740993",
            ),
            (
                json!({ "amount": -9_007_199_254_740_993_i64 }),
                "operations.4.values.amount",
                "-9007199254740993",
            ),
            (
                json!({ "count": 18_446_744_073_709_551_615_u64 }),
                "operations.4.values.count",
                "18446744073709551615",
            ),
            (
                json!({ "memo": { "deep": [1, 1_152_921_504_606_846_976_i64] } }),
                "operations.4.values.memo.deep.1",
                "1152921504606846976",
            ),
        ] {
            let refused = judge_values(4, &columns, &values(sent), false, &[]).unwrap_err();
            assert!(
                matches!(&refused, CoreError::Validation { code, server: None, .. }
                    if code == "validation_error"),
                "{refused:?}"
            );
            let text = refused.to_string();
            assert!(text.contains(named), "{text}");
            assert!(
                text.contains(&format!("Must be a whole number that Marfa serves back with the same digits, not {digits}")),
                "{text}"
            );
        }
        // The witness: a whole number a float holds, a fraction and a large float are taken.
        for sent in [
            json!({ "amount": 9_007_199_254_740_992_i64 }),
            json!({ "amount": 1_152_921_504_606_847_000_u64 }),
            json!({ "amount": 1.5, "count": 9_007_199_254_740_991_i64 }),
            json!({ "amount": 1.234_567_890_123_456_8e29 }),
        ] {
            judge_values(0, &columns, &values(sent.clone()), false, &[]).unwrap_or_else(|error| {
                panic!("{sent}: {error}");
            });
        }
    }

    #[test]
    fn a_batch_the_server_would_refuse_is_a_validation_naming_the_operation() {
        let id = "01a1b75e-2d9d-775a-930a-6b3d1207edae";
        let columns = values(json!({ "count": { "type": "integer" } }));
        let too_many = vec![json!({ "op": "put", "values": {} }); rows::MAX_OPERATIONS + 1];
        for (sent, named) in [
            (vec![], "operations"),
            (too_many, "operations"),
            (vec![json!({ "op": "move", "id": id })], "operations.0.op"),
            (
                vec![json!({ "op": "put", "id": "not-a-row" })],
                "operations.0.id",
            ),
            (
                vec![json!({ "op": "delete", "id": id, "values": {} })],
                "operations.0.values",
            ),
            (
                vec![json!({ "op": "put", "values": "count" })],
                "operations.0.values",
            ),
            (
                vec![json!({ "op": "patch", "id": id, "values": {}, "expect": { "count": 1 } })],
                "operations.0.expect",
            ),
            (
                vec![
                    json!({ "op": "put", "values": {} }),
                    json!({ "op": "delete", "id": id, "expect": {} }),
                ],
                "operations.1.expect",
            ),
            (
                vec![json!({ "op": "put", "values": {}, "version": 0 })],
                "operations.0.version",
            ),
            (
                vec![json!({ "op": "patch", "id": id, "values": {}, "version": 3 })],
                "operations.0.version",
            ),
            (
                vec![json!({
                    "op": "delete",
                    "id": id,
                    "version": 3,
                    "fingerprint": format!("1:{}", "ab".repeat(32)),
                })],
                "operations.0.fingerprint",
            ),
        ] {
            let refused = operations(&sent).unwrap_err();
            assert!(
                matches!(&refused, CoreError::Validation { code, server: None, .. }
                    if code == "validation_error"),
                "{refused:?}"
            );
            assert!(refused.to_string().contains(named), "{refused}");
        }
        for (sent, named) in [
            (json!({ "count": "many" }), "operations.2.values.count"),
            (json!({ "other": 1 }), "operations.2.values.other"),
        ] {
            let refused = judge_values(2, &columns, &values(sent), false, &[]).unwrap_err();
            assert!(
                matches!(&refused, CoreError::Validation { code, server: None, .. }
                    if code == "validation_error"),
                "{refused:?}"
            );
            assert!(refused.to_string().contains(named), "{refused}");
        }
    }

    fn judged(columns: &Value, sent: Vec<Value>) -> Result<()> {
        let conn = Connection::open_in_memory().unwrap();
        let columns = values(columns.clone());
        let ops = operations(&sent).unwrap();
        judge_rows(&conn, "item", "table", &columns, &ops, &sent, false)
    }

    #[test]
    fn a_batch_keeps_what_the_copy_cannot_tell_of_a_rows_withheld_columns_across_its_operations() {
        let columns = json!({
            "count": { "type": "integer", "required": true },
            "ref": { "type": "item", "required": true },
        });
        let id = "01a1b75e-2d9d-775a-930a-6b3d1207edae";
        let other = "01a1b75e-2d9d-775a-930a-6b3d1207edaf";
        let put =
            |id: &str, count: i64| json!({ "op": "put", "id": id, "values": { "count": count } });
        judged(&columns, vec![put(id, 1), put(id, 2)]).unwrap();
        judged(&columns, vec![put(id, 1), put(other, 1), put(id, 2)]).unwrap();
        judged(
            &columns,
            vec![
                put(id, 1),
                json!({ "op": "patch", "id": id, "values": { "count": 3 } }),
                put(id, 2),
            ],
        )
        .unwrap();
        let after_delete = judged(
            &columns,
            vec![put(id, 1), json!({ "op": "delete", "id": id }), put(id, 2)],
        )
        .unwrap_err();
        assert!(
            after_delete.to_string().contains("operations.2.values.ref"),
            "{after_delete}"
        );
        let fresh = judged(
            &columns,
            vec![put(id, 1), json!({ "op": "put", "values": { "count": 1 } })],
        )
        .unwrap_err();
        assert!(
            fresh.to_string().contains("operations.1.values.ref"),
            "{fresh}"
        );
    }

    #[test]
    fn a_copy_that_cannot_see_the_row_refuses_what_the_server_would_whatever_the_row_holds() {
        let columns = json!({
            "count": { "type": "integer", "required": true },
            "ref": { "type": "item", "required": true },
            "note": { "type": "string" },
        });
        let id = "01a1b75e-2d9d-775a-930a-6b3d1207edae";
        let missing = judged(
            &columns,
            vec![json!({ "op": "put", "id": id, "values": { "ref": id } })],
        )
        .unwrap_err();
        assert!(
            missing.to_string().contains("operations.0.values.count"),
            "{missing}"
        );
        assert!(matches!(
            &missing,
            CoreError::Validation { code, .. } if code == "validation_error"
        ));
        judged(
            &columns,
            vec![json!({ "op": "put", "id": id, "values": { "count": 1 } })],
        )
        .unwrap();
        let fresh = judged(
            &columns,
            vec![json!({ "op": "put", "values": { "count": 1 } })],
        )
        .unwrap_err();
        assert!(
            fresh.to_string().contains("operations.0.values.ref"),
            "{fresh}"
        );
        let wide = "x".repeat(rows::MAX_ROW_BYTES);
        let long = judged(
            &columns,
            vec![
                json!({ "op": "put", "id": id, "values": { "count": 1, "ref": id } }),
                json!({ "op": "put", "id": id, "values": { "count": 1, "ref": id, "note": wide } }),
            ],
        )
        .unwrap_err();
        assert!(long.to_string().contains("operations.1.values"), "{long}");
        judged(
            &columns,
            vec![json!({ "op": "patch", "id": id, "values": { "note": wide } })],
        )
        .unwrap();
        let grown = judged(
            &columns,
            vec![
                json!({ "op": "put", "id": id, "values": { "count": 1, "ref": id, "note": "x".repeat(rows::MAX_ROW_BYTES - 120) } }),
                json!({ "op": "patch", "id": id, "values": { "note": wide } }),
            ],
        )
        .unwrap_err();
        assert!(grown.to_string().contains("operations.1.values"), "{grown}");
    }

    fn kept(conn: &Connection) -> (Vec<String>, Vec<(String, String, i64)>) {
        let batches = conn
            .prepare("SELECT batch FROM rows_seen ORDER BY batch")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let states = conn
            .prepare("SELECT id, batch, seq FROM rows_seen_beneath ORDER BY id, seq")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        (batches, states)
    }

    fn sent_over(conn: &Connection, write: &str, seq: i64, row: &str) {
        conn.execute(
            "INSERT INTO queue (seq, id, kind, item_id, row_table, idempotency_key, payload, sent, queued_at)
             VALUES (?1, ?2, 'write_rows', 'item', 'steps', ?2, '{}', 1, 'at')",
            params![seq, write],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO rows_laid (write_id, seq, item_id, name, id, ops, at)
             VALUES (?1, ?2, 'item', 'steps', ?3, '[]', 'at')",
            params![write, seq, row],
        )
        .unwrap();
    }

    fn seen(conn: &Connection, batch: &str, row: &str) {
        before_batch(conn, "item", "steps", batch, [row]).unwrap();
        applied_batch(conn, "item", "steps", batch).unwrap();
    }

    #[test]
    fn a_write_moved_behind_kept_rows_still_finds_the_change_it_did_not_see() {
        const A: &str = "019a5b1e-7c41-7d2e-9f3a-5b8c2d4e6f70";
        const B: &str = "019a5b1e-7c41-7d2e-9f3a-5b8c2d4e6f71";
        for kept in [false, true] {
            let conn = store::testing::conn();
            conn.execute(
                "INSERT INTO item_tables (item_id, name, state) VALUES ('item', 'steps', 'whole')",
                [],
            )
            .unwrap();
            let theirs = Held {
                values: values(json!({ "count": 5 })),
                withheld: Vec::new(),
                updated_at: "2026-11-19T10:00:00.000Z".into(),
                version: Some(2),
            };
            set_beneath(&conn, "item", "steps", A, Some(&theirs)).unwrap();
            let ops = json!([{ "op": "patch", "id": A, "values": { "count": 2 } }]);
            conn.execute(
                "INSERT INTO queue (seq, id, kind, item_id, row_table, idempotency_key, payload, sent, queued_at, read)
                 VALUES (1, 'w', 'write_rows', 'item', 'steps', 'w', ?1, 0, 'at', ?2)",
                params![
                    json!({ "operations": ops }).to_string(),
                    json!({ "rows": { A: { "count": 1 } } }).to_string()
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO rows_laid (write_id, seq, item_id, name, id, ops, at)
                 VALUES ('w', 1, 'item', 'steps', ?1, ?2, 'at')",
                [A, &ops.to_string()],
            )
            .unwrap();
            if kept {
                let delete = Op::Delete {
                    id: B.into(),
                    version: None,
                };
                keep(&conn, "item", "steps", &[delete]).unwrap();
            }
            let write = store::queued_write(&conn, "w").unwrap().unwrap();
            let results = [json!({ "id": A, "outcome": "patched" })];
            let conflicts = taken(
                &conn,
                "item",
                "steps",
                None,
                &[Taken {
                    write: &write,
                    results: &results,
                }],
            )
            .unwrap();
            assert_eq!(
                conflicts,
                vec![vec![RowConflict {
                    row: A.into(),
                    column: "count".into(),
                }]],
                "kept {kept}"
            );
        }
    }

    const NUMBER_ROW: &str = "019a5b1e-7c41-7d2e-9f3a-5b8c2d4e6f72";

    fn judged_write(
        held: Value,
        shown: Value,
        ops: Value,
        outcome: &str,
    ) -> (Connection, Vec<RowConflict>) {
        let conn = store::testing::conn();
        conn.execute(
            "INSERT INTO item_tables (item_id, name, state) VALUES ('item', 'steps', 'whole')",
            [],
        )
        .unwrap();
        let held = Held {
            values: values(held),
            withheld: Vec::new(),
            updated_at: "2026-11-19T10:00:00.000Z".into(),
            version: Some(2),
        };
        set_beneath(&conn, "item", "steps", NUMBER_ROW, Some(&held)).unwrap();
        conn.execute(
            "INSERT INTO queue (seq, id, kind, item_id, row_table, idempotency_key, payload, sent, queued_at, read)
             VALUES (1, 'w', 'write_rows', 'item', 'steps', 'w', ?1, 0, 'at', ?2)",
            params![
                json!({ "operations": ops }).to_string(),
                json!({ "rows": { NUMBER_ROW: shown } }).to_string()
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO rows_laid (write_id, seq, item_id, name, id, ops, at)
             VALUES ('w', 1, 'item', 'steps', ?1, ?2, 'at')",
            [NUMBER_ROW, &ops.to_string()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO queue (seq, id, kind, item_id, row_table, idempotency_key, payload, sent, queued_at)
             VALUES (2, 'later', 'write_rows', 'item', 'steps', 'later', '{}', 0, 'at')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO rows_laid (write_id, seq, item_id, name, id, ops, at)
             VALUES ('later', 2, 'item', 'steps', ?1, ?2, 'at')",
            [
                NUMBER_ROW,
                &json!([{ "op": "patch", "id": NUMBER_ROW, "values": { "note": "z" } }])
                    .to_string(),
            ],
        )
        .unwrap();
        let write = store::queued_write(&conn, "w").unwrap().unwrap();
        let results = [json!({ "id": NUMBER_ROW, "outcome": outcome })];
        let conflicts = taken(
            &conn,
            "item",
            "steps",
            None,
            &[Taken {
                write: &write,
                results: &results,
            }],
        )
        .unwrap()
        .remove(0);
        (conn, conflicts)
    }

    #[test]
    fn a_number_that_reads_as_the_same_value_is_no_clash() {
        let patch = |count: Value| json!([{ "op": "patch", "id": NUMBER_ROW, "values": { "count": count } }]);
        let put =
            |count: Value| json!([{ "op": "put", "id": NUMBER_ROW, "values": { "count": count } }]);
        let clash = || {
            vec![RowConflict {
                row: NUMBER_ROW.into(),
                column: "count".into(),
            }]
        };
        for ops in [patch(json!(1.0)), put(json!(1.0))] {
            let (_, none) =
                judged_write(json!({ "count": 1 }), json!({ "count": 5 }), ops, "patched");
            assert_eq!(none, Vec::new());
        }
        for ops in [patch(json!(2)), put(json!(2))] {
            let (_, none) = judged_write(
                json!({ "count": 1 }),
                json!({ "count": 1.0 }),
                ops,
                "patched",
            );
            assert_eq!(none, Vec::new());
        }
        // The witnesses: another value is a clash both ways.
        for ops in [patch(json!(2.0)), put(json!(2.0))] {
            let (_, found) =
                judged_write(json!({ "count": 1 }), json!({ "count": 5 }), ops, "patched");
            assert_eq!(found, clash());
        }
        for ops in [patch(json!(2)), put(json!(2))] {
            let (_, found) = judged_write(
                json!({ "count": 1 }),
                json!({ "count": 5.0 }),
                ops,
                "patched",
            );
            assert_eq!(found, clash());
        }
    }

    #[test]
    fn a_row_a_write_left_unchanged_keeps_the_number_forms_it_held() {
        let id = NUMBER_ROW;
        for ops in [
            json!([{ "op": "patch", "id": id, "values": { "count": 1.0, "note": "a" } }]),
            json!([{ "op": "put", "id": id, "values": { "count": 1.0, "note": "a" } }]),
        ] {
            let (conn, _) = judged_write(
                json!({ "count": 1, "note": "a" }),
                json!({ "count": 1, "note": "a" }),
                ops,
                "unchanged",
            );
            let row = beneath(&conn, "item", "steps", id)
                .unwrap()
                .flatten()
                .unwrap();
            assert!(!row.values["count"].is_f64(), "{:?}", row.values);
            assert_eq!(row.values, values(json!({ "count": 1, "note": "a" })));
            assert_eq!(row.updated_at, "2026-11-19T10:00:00.000Z");
        }
        // The witness: another number lands as it was sent.
        let held = Held {
            values: values(json!({ "count": 1 })),
            withheld: Vec::new(),
            updated_at: "then".into(),
            version: Some(3),
        };
        let put = apply(
            Some(held),
            &[Op::Put {
                id: id.into(),
                values: values(json!({ "count": 2.0 })),
            }],
            id,
            "now",
        )
        .unwrap();
        assert!(put.values["count"].is_f64());
    }

    #[test]
    fn a_rows_kept_states_are_bounded_and_go_once_no_sent_write_waits_for_its_answer() {
        let conn = store::testing::conn();
        conn.execute(
            "INSERT INTO item_tables (item_id, name, state) VALUES ('item', 'steps', 'whole')",
            [],
        )
        .unwrap();
        sent_over(&conn, "first", 1, "a");
        sent_over(&conn, "second", 2, "b");
        for batch in 0..=ROW_STATES_KEPT {
            seen(&conn, &format!("a{batch:02}"), "a");
        }
        seen(&conn, "b", "b");
        let (batches, states) = kept(&conn);
        assert_eq!(batches.len(), ROW_STATES_KEPT as usize + 2);
        let of_a: Vec<i64> = states
            .iter()
            .filter(|(row, _, _)| row == "a")
            .map(|(_, _, seq)| *seq)
            .collect();
        assert_eq!(of_a, (2..=ROW_STATES_KEPT + 1).collect::<Vec<_>>());

        for verdict in ["dead", "blocked"] {
            conn.execute(
                "UPDATE queue SET verdict = ?1 WHERE id = 'first'",
                [verdict],
            )
            .unwrap();
            assert_eq!(kept(&conn), (batches.clone(), states.clone()), "{verdict}");
        }
        conn.execute("UPDATE queue SET verdict = NULL WHERE id = 'first'", [])
            .unwrap();
        assert_eq!(kept(&conn), (batches.clone(), states.clone()));

        conn.execute(
            "UPDATE queue SET verdict = 'accepted' WHERE id = 'first'",
            [],
        )
        .unwrap();
        let (left, states) = kept(&conn);
        assert_eq!(left, batches, "the second write still waits on the table");
        assert_eq!(states, vec![("b".into(), "b".into(), 1)]);

        conn.execute("DELETE FROM queue WHERE id = 'second'", [])
            .unwrap();
        assert_eq!(kept(&conn), (Vec::new(), Vec::new()));

        sent_over(&conn, "third", 3, "c");
        seen(&conn, "c", "c");
        assert_eq!(kept(&conn).0, vec!["c".to_string()]);
        conn.execute("UPDATE queue SET sent = 0 WHERE id = 'third'", [])
            .unwrap();
        assert_eq!(kept(&conn), (Vec::new(), Vec::new()));
    }
}
