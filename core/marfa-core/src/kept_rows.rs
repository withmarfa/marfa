//! A row write kept after a restore, sent only against the row the person inspected (`device/restored-rows-release` and the statements after it).

use std::collections::BTreeMap;

use marfa_rules::number;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value, json};

use crate::error::CoreError;
use crate::http::Answer;
use crate::model::{QueuedWrite, Verdict, WriteKind};
use crate::row_writes::{self, Op};
use crate::store::{self, Cached};
use crate::{Core, Result};

/// The row a kept write is sent against.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Base {
    /// 0 where the server held no row.
    pub version: i64,
    /// `None` where the server withholds a value of the row from the key.
    pub fingerprint: Option<String>,
    /// The values of the row the key may read, where it withholds one.
    pub expect: Option<Map<String, Value>>,
    /// The row the copy held, which a patch of an absent row puts back.
    pub whole: Option<Map<String, Value>>,
    /// The copy lacks a value of the row.
    pub partial: bool,
}

impl Base {
    pub(crate) fn absent(&self) -> bool {
        self.version == 0
    }

    fn withheld(&self) -> bool {
        !self.absent() && self.fingerprint.is_none()
    }
}

type Stored = (
    i64,
    Option<String>,
    Option<String>,
    Option<String>,
    bool,
    bool,
);

fn object(text: Option<&str>) -> Result<Option<Map<String, Value>>> {
    text.map(|text| match serde_json::from_str(text)? {
        Value::Object(values) => Ok(values),
        _ => Err(CoreError::Store("a kept row base is not an object".into())),
    })
    .transpose()
}

fn read((version, fingerprint, expect, whole, partial, _): Stored) -> Result<Base> {
    Ok(Base {
        version,
        fingerprint,
        expect: object(expect.as_deref())?,
        whole: object(whole.as_deref())?,
        partial,
    })
}

// A base that does not parse is left out, so one bad row never fails a whole drain.
fn bases(conn: &Connection, write: &str) -> Result<BTreeMap<String, (Base, bool)>> {
    let mut query = conn.prepare_cached(
        "SELECT id, version, fingerprint, expect, whole, partial, rebased FROM row_bases
          WHERE write_id = ?1",
    )?;
    let rows = query.query_map([write], |row| {
        Ok((
            row.get::<_, String>(0)?,
            (
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
            ),
        ))
    })?;
    let mut bases = BTreeMap::new();
    for row in rows {
        let (id, stored): (String, Stored) = match row {
            Err(error) if error.sqlite_error_code().is_none() => continue,
            row => row?,
        };
        let rebased = stored.5;
        if let Ok(base) = read(stored) {
            bases.insert(id, (base, rebased));
        }
    }
    Ok(bases)
}

pub(crate) fn record(
    conn: &Connection,
    write: &str,
    id: &str,
    base: &Base,
    rebased: bool,
) -> Result<()> {
    let text = |values: &Option<Map<String, Value>>| values.as_ref().map(number::object);
    conn.prepare_cached(
        "INSERT INTO row_bases (write_id, id, version, fingerprint, expect, whole, partial, rebased)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT (write_id, id) DO UPDATE SET
           version = excluded.version, fingerprint = excluded.fingerprint,
           expect = excluded.expect, whole = excluded.whole, partial = excluded.partial,
           rebased = excluded.rebased",
    )?
    .execute(params![
        write,
        id,
        base.version,
        base.fingerprint,
        text(&base.expect),
        text(&base.whole),
        base.partial,
        rebased
    ])?;
    Ok(())
}

/// A write whose base another writer's change set (`device/restored-rebased-release-one`).
pub(crate) fn rebased(conn: &Connection, write: &str) -> Result<bool> {
    Ok(conn
        .query_row_cached(
            "SELECT 1 FROM row_bases WHERE write_id = ?1 AND rebased = 1",
            [write],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// A kept write goes alone, so an answer about its rows is about it only.
pub(crate) fn kept(conn: &Connection, write: &str) -> Result<bool> {
    Ok(conn
        .query_row_cached(
            "SELECT 1 FROM row_bases WHERE write_id = ?1 LIMIT 1",
            [write],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// Lets go of each base of a kept write that does not read and notes the rows left without one; answers whether it found any. A write blocked `server_restored` was compared, so one with no base lacks them all.
pub(crate) fn let_go_unread(conn: &Connection, write: &QueuedWrite) -> Result<bool> {
    if write.kind != WriteKind::WriteRows
        || !(kept(conn, &write.id)?
            || write.blocked_reason() == Some(crate::model::BlockedReason::ServerRestored))
    {
        return Ok(false);
    }
    let Ok(ops) = row_writes::queued_ops(&write.body) else {
        return Ok(false);
    };
    let read = bases(conn, &write.id)?;
    let known = store::unread_bases(conn, &write.id)?;
    let unread: Vec<&str> = ops
        .iter()
        .map(Op::id)
        .filter(|id| !read.contains_key(*id))
        .collect();
    if unread.iter().all(|id| known.iter().any(|row| row == id)) {
        return Ok(false);
    }
    let unread = serde_json::to_string(&unread)?;
    conn.prepare_cached(
        "DELETE FROM row_bases
          WHERE write_id = ?1 AND id IN (SELECT value FROM json_each(?2))",
    )?
    .execute([&write.id, &unread])?;
    store::record_unread_bases(conn, &write.id, &unread)?;
    Ok(true)
}

/// The operation a base sends: a patch of an absent row as a put of the whole row the copy held (`device/restored-rows-release-absent`), and a put of a row holding a withheld value as a patch of the columns the key may read (`device/restored-rows-release-withheld`). `None` where nothing is left to send: a delete of a row already gone.
pub(crate) fn reshaped(op: Op, base: &Base) -> Option<Op> {
    match op {
        Op::Patch { id, .. } if base.absent() && base.whole.is_some() => Some(Op::Put {
            id,
            values: base.whole.clone().unwrap_or_default(),
        }),
        Op::Delete { .. } if base.absent() => None,
        Op::Put { id, mut values } if base.withheld() => {
            for column in base.expect.iter().flat_map(Map::keys) {
                values.entry(column.clone()).or_insert(Value::Null);
            }
            Some(Op::Patch { id, values })
        }
        op => Some(op),
    }
}

/// The operation kept for a base found at the comparison, which never finds a delete of an absent row.
pub(crate) fn shaped(op: Op, base: &Base) -> Op {
    match reshaped(op.clone(), base) {
        Some(shaped) => shaped,
        None => op,
    }
}

pub(crate) enum Prepared {
    Send(String),
    /// `device/restored-rows-absent-partial`: kept blocked, unsent.
    Blocked,
}

fn expect_of(op: &Op, base: &Base) -> Option<Value> {
    let expect = base.expect.as_ref()?;
    let named: Map<String, Value> = match op {
        Op::Patch { values, .. } => values
            .keys()
            .map(|column| {
                (
                    column.clone(),
                    expect.get(column).cloned().unwrap_or(Value::Null),
                )
            })
            .collect(),
        _ => expect.clone(),
    };
    (!named.is_empty()).then_some(Value::Object(named))
}

/// The body a kept write is sent with: every operation names the row the person inspected (`device/restored-rows-release`, `device/restored-rows-bulk-release`), but one whose base did not read (`device/record-unread-rows-release`). `None` for a write that is not kept.
pub(crate) fn prepare(conn: &Connection, write: &QueuedWrite) -> Result<Option<Prepared>> {
    if write.kind != WriteKind::WriteRows {
        return Ok(None);
    }
    let bases = bases(conn, &write.id)?;
    if bases.is_empty() {
        return Ok(None);
    }
    let unread = store::unread_bases(conn, &write.id)?;
    let mut sent = Vec::new();
    for op in row_writes::queued_ops(&write.body)? {
        let Some((base, _)) = bases.get(op.id()) else {
            if unread.iter().any(|id| id == op.id()) {
                sent.push(op.printed());
                continue;
            }
            return Ok(Some(Prepared::Blocked));
        };
        let mut printed = op.printed();
        match &op {
            Op::Put { .. } if base.absent() && !base.partial => {
                printed["version"] = json!(0);
            }
            _ if base.absent() => return Ok(Some(Prepared::Blocked)),
            Op::Put { .. } if base.withheld() => return Ok(Some(Prepared::Blocked)),
            _ => {
                printed["version"] = json!(base.version);
                match &base.fingerprint {
                    Some(fingerprint) => printed["fingerprint"] = json!(fingerprint),
                    None => {
                        if let Some(expect) = expect_of(&op, base) {
                            printed["expect"] = expect;
                        }
                    }
                }
            }
        }
        sent.push(printed);
    }
    Ok(Some(Prepared::Send(number::json(
        &json!({ "operations": sent }),
    ))))
}

/// Moves `alone` into a kept write of its own with their bases, so the rest of `write` is not held with them (`device/restored-rows-absent-partial`).
fn set_apart(
    conn: &Connection,
    write: &QueuedWrite,
    alone: &[Op],
    bases: &mut BTreeMap<String, (Base, bool)>,
) -> Result<()> {
    let (Some(item), Some(table)) = (write.item_id.as_deref(), write.table.as_deref()) else {
        return Ok(());
    };
    for split in row_writes::keep(conn, item, table, alone)? {
        let named: Vec<String> = conn
            .prepare_cached("SELECT id FROM rows_laid WHERE write_id = ?1")?
            .query_map([&split], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for id in named {
            if let Some((base, rebased)) = bases.remove(&id) {
                record(conn, &split, &id, &base, rebased)?;
                conn.prepare_cached("DELETE FROM row_bases WHERE write_id = ?1 AND id = ?2")?
                    .execute(params![write.id, id])?;
            }
        }
    }
    Ok(())
}

/// The base of a row the server does not hold.
fn absent_as_shown(conn: &Connection, item: &str, table: &str, id: &str) -> Result<Base> {
    let shown = row_writes::shown_row(conn, item, table, id)?;
    Ok(Base {
        partial: shown.as_ref().is_some_and(|(_, withheld)| *withheld),
        whole: shown.map(|(values, _)| values),
        ..Base::default()
    })
}

/// A kept write queued before the store kept bases names the row the copy holds beneath it; a row the copy knows nothing of stays blocked in a kept write of its own (`device/write-unproven-blocked`).
pub(crate) fn rebuild(conn: &Connection, write: &QueuedWrite) -> Result<()> {
    if write.kind != WriteKind::WriteRows
        || write.blocked_reason() != Some(crate::model::BlockedReason::ServerRestored)
        || kept(conn, &write.id)?
    {
        return Ok(());
    }
    let (Some(item), Some(table)) = (write.item_id.as_deref(), write.table.as_deref()) else {
        return Ok(());
    };
    let mut bases = BTreeMap::new();
    let (mut sendable, mut alone) = (Vec::new(), Vec::new());
    for op in row_writes::queued_ops(&write.body)? {
        let id = op.id().to_string();
        let base = match row_writes::server_held(conn, item, table, &id)? {
            Some(Some(row_writes::ServerRow {
                values,
                withheld,
                version: Some(version),
            })) => Base {
                version,
                fingerprint: (!withheld).then(|| crate::fingerprints::of_row(&values)),
                expect: withheld.then_some(values),
                ..Base::default()
            },
            Some(None) => absent_as_shown(conn, item, table, &id)?,
            _ => Base {
                partial: true,
                ..Base::default()
            },
        };
        let Some(op) = reshaped(op, &base) else {
            continue;
        };
        match op {
            Op::Put { .. } if base.absent() && !base.partial => sendable.push(op),
            _ if base.absent() => alone.push(op),
            _ => sendable.push(op),
        }
        bases.insert(id, (base, false));
    }
    if !sendable.is_empty() && !alone.is_empty() {
        set_apart(conn, write, &alone, &mut bases)?;
    } else {
        sendable.append(&mut alone);
    }
    for (id, (base, rebased)) in &bases {
        record(conn, &write.id, id, base, *rebased)?;
    }
    row_writes::reshape(conn, write, &sendable)?;
    if sendable.is_empty() {
        store::record_verdict(
            conn,
            &write.id,
            &store::Answered {
                verdict: Verdict::Accepted,
                reason: None,
                answer: None,
                conflicted_copy_id: None,
            },
        )?;
    }
    Ok(())
}

/// What the answer to a kept write left, settled here.
pub(crate) enum Answered {
    /// Kept blocked `server_restored` with the base the answer gave.
    Blocked,
    /// Nothing is left to send: the rows it named are gone.
    Done,
}

fn row_of(entry: &Value) -> Option<(&str, i64, Option<String>)> {
    let id = entry.get("id")?.as_str()?;
    let version = match entry.get("version") {
        Some(Value::Null) | None => 0,
        Some(version) => version.as_i64()?,
    };
    let fingerprint = entry
        .get("fingerprint")
        .and_then(Value::as_str)
        .map(str::to_string);
    Some((id, version, fingerprint))
}

/// `device/restored-rows-changed`, `-changed-base`, `-patch-gone` and `device/restored-undeclared-kept`. `None` for an answer the ordinary settle takes.
pub(crate) fn answered(
    core: &Core,
    write: &QueuedWrite,
    answer: &std::result::Result<Answer, CoreError>,
) -> Result<Option<Answered>> {
    let Ok(answer) = answer else {
        return Ok(None);
    };
    if write.kind != WriteKind::WriteRows || answer.is_success() {
        return Ok(None);
    }
    let gone = (answer.status, answer.code.as_str()) == (404, "row_not_found");
    let changed = (answer.status, answer.code.as_str()) == (409, "row_changed");
    let body: Value = serde_json::from_str(&answer.body).unwrap_or(Value::Null);
    let binned = (answer.status, answer.code.as_str()) == (404, "item_not_found")
        && body.pointer("/error/details/trashed") == Some(&Value::Bool(true));
    if !gone && !changed && !binned && !crate::recovery::undeclared(answer) {
        return Ok(None);
    }
    let mut conn = core.conn()?;
    let tx = conn.transaction()?;
    let mut bases = bases(&tx, &write.id)?;
    if bases.is_empty() {
        return Ok(None);
    }
    let details = body
        .pointer("/error/details")
        .cloned()
        .unwrap_or(Value::Null);
    let ops = row_writes::queued_ops(&write.body)?;
    if changed {
        for entry in details
            .get("rows")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some((id, version, fingerprint)) = row_of(entry) else {
                continue;
            };
            if let Some((base, rebased)) = bases.get_mut(id) {
                let withheld = version != 0 && fingerprint.is_none();
                base.version = version;
                base.fingerprint = fingerprint;
                if !withheld {
                    base.expect = None;
                }
                *rebased = true;
            }
        }
        if let Some(row) = details.get("row")
            && let Some(id) = row.get("id").and_then(Value::as_str)
            && let Some(Value::Object(values)) = row.get("values")
            && let Some((base, _)) = bases.get_mut(id)
        {
            let mut expect = base.expect.clone().unwrap_or_default();
            expect.extend(values.clone());
            base.expect = Some(expect);
        }
    } else if gone
        && let Some(id) = details.get("id").and_then(Value::as_str)
        && ops
            .iter()
            .any(|op| op.id() == id && matches!(op, Op::Patch { .. }))
        && let (Some(item), Some(table)) = (write.item_id.as_deref(), write.table.as_deref())
    {
        let (base, _) = bases.entry(id.to_string()).or_default();
        *base = match base.whole.take() {
            Some(whole) => Base {
                whole: Some(whole),
                partial: base.partial,
                ..Base::default()
            },
            None => absent_as_shown(&tx, item, table, id)?,
        };
        base.partial |= base.whole.is_none();
        let mut unread = store::unread_bases(&tx, &write.id)?;
        if let Some(at) = unread.iter().position(|row| row == id) {
            unread.remove(at);
            store::record_unread_bases(&tx, &write.id, &serde_json::to_string(&unread)?)?;
        }
    }
    let mut kept = Vec::with_capacity(ops.len());
    let mut alone = Vec::new();
    for op in ops {
        let id = op.id().to_string();
        match bases.get(&id) {
            Some((base, _)) if base.absent() && base.partial => alone.extend(reshaped(op, base)),
            Some((base, _)) => kept.extend(reshaped(op, base)),
            None => kept.push(op),
        }
    }
    if !kept.is_empty() && !alone.is_empty() {
        set_apart(&tx, write, &alone, &mut bases)?;
    } else {
        kept.append(&mut alone);
    }
    for (id, (base, rebased)) in &bases {
        record(&tx, &write.id, id, base, *rebased)?;
    }
    let done = kept.is_empty();
    row_writes::reshape(&tx, write, &kept)?;
    let reason = crate::recovery::BLOCKED.as_str();
    store::record_verdict(
        &tx,
        &write.id,
        &store::Answered {
            verdict: if done {
                Verdict::Accepted
            } else {
                Verdict::Blocked
            },
            reason: (!done).then_some(reason),
            answer: Some(&answer.body),
            conflicted_copy_id: None,
        },
    )?;
    if !done {
        // The server took nothing of it, so it waits as one never sent (`device/restored-rows-first`).
        row_writes::spend_key(&tx, &write.id)?;
        store::mark_unsent(&tx, &write.id)?;
    }
    row_writes::flush(&tx)?;
    tx.commit()?;
    Ok(Some(if done {
        Answered::Done
    } else {
        Answered::Blocked
    }))
}
