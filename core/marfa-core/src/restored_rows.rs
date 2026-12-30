use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::atomic::AtomicBool;

use marfa_rules::catalog::Catalog;
use marfa_rules::number;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value};

use crate::http::Http;
use crate::kept_rows;
use crate::model::{BlockedReason, QueuedWrite, Verdict, WriteKind};
use crate::row_writes::{self, Op};
use crate::store::restored::{kept, not_kept, shown_floor};
use crate::store::{self, Cached};
use crate::wire::RowsEvent;
use crate::{Core, CoreError, Result};

pub(crate) mod aside;
mod batches;
mod undos;

pub(crate) use batches::Log;
use batches::Logged;

pub(crate) fn batch_seen(conn: &Connection, batch: &str) -> Result<bool> {
    Ok(conn
        .query_row_cached("SELECT 1 FROM rows_seen WHERE batch = ?1", [batch], |_| {
            Ok(())
        })
        .optional()?
        .is_some())
}

/// What a write, or the writes of this device to a row in the order the server answered them, left of the row (`device/restored-rows-final`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Effect {
    /// The whole row, `None` for the one the copy holds.
    Put(Option<Map<String, Value>>),
    Patch(Map<String, Value>),
    Delete,
}

impl Effect {
    fn then(self, next: Effect) -> Effect {
        match (self, next) {
            (Effect::Put(row), Effect::Patch(set)) => Effect::Put(row.map(|row| laid(row, set))),
            (Effect::Patch(mut set), Effect::Patch(more)) => {
                set.extend(more);
                Effect::Patch(set)
            }
            (_, next) => next,
        }
    }

    /// What a later write the server holds leaves of it.
    fn under(self, held: &Effect) -> Option<Effect> {
        match (self, held) {
            (Effect::Patch(mut set), Effect::Patch(over)) => {
                set.retain(|column, _| !over.contains_key(column));
                (!set.is_empty()).then_some(Effect::Patch(set))
            }
            (put @ Effect::Put(_), Effect::Patch(_)) => Some(put.then(held.clone())),
            _ => None,
        }
    }

    fn of(outcome: Option<&str>, op: Option<&Op>, result: &Value) -> Option<Effect> {
        match (outcome?, op) {
            ("deleted", _) => Some(Effect::Delete),
            ("created" | "replaced" | "patched" | "unchanged" | "absent", Some(op)) => {
                Some(op.into())
            }
            // An undo answers the row it put back (`tables/undo-answer-rows`).
            ("created" | "replaced" | "patched", None) => {
                let row = result.get("values").and_then(Value::as_object).cloned();
                Some(Effect::Put(row))
            }
            _ => None,
        }
    }
}

impl From<&Op> for Effect {
    fn from(op: &Op) -> Self {
        match op {
            Op::Put { values, .. } => Effect::Put(Some(laid(Map::new(), values.clone()))),
            Op::Patch { values, .. } => Effect::Patch(values.clone()),
            Op::Delete { .. } => Effect::Delete,
        }
    }
}

fn laid(mut row: Map<String, Value>, set: Map<String, Value>) -> Map<String, Value> {
    row.extend(set);
    row.retain(|_, value| !value.is_null());
    row
}

/// Each row's effect, with the fingerprint the last result for it gave and whether every result for it changed nothing.
fn effects(
    write: &QueuedWrite,
    results: &[Value],
) -> BTreeMap<String, (Effect, Option<String>, bool)> {
    // A patch whose operations cannot be read is kept as the whole row the copy holds.
    let ops = match write.kind {
        WriteKind::WriteRows => row_writes::queued_ops(&write.body).ok(),
        _ => None,
    };
    let mut effects: BTreeMap<String, (Effect, Option<String>, bool)> = BTreeMap::new();
    for (at, result) in results.iter().enumerate() {
        let Some(id) = result.get("id").and_then(Value::as_str) else {
            continue;
        };
        let op = ops.as_ref().and_then(|ops| ops.get(at));
        let outcome = result.get("outcome").and_then(Value::as_str);
        let Some(effect) = Effect::of(outcome, op, result) else {
            continue;
        };
        let fingerprint = result
            .get("fingerprint")
            .and_then(Value::as_str)
            .map(str::to_string);
        let idle = matches!(outcome, Some("unchanged" | "absent"));
        let (effect, idle) = match effects.remove(id) {
            Some((before, _, was_idle)) => (before.then(effect), was_idle && idle),
            None => (effect, idle),
        };
        effects.insert(id.to_string(), (effect, fingerprint, idle));
    }
    effects
}

pub(crate) fn keep_receipts(
    conn: &Connection,
    write: &QueuedWrite,
    batch: &str,
    at: &str,
    results: &[Value],
    seen: bool,
) -> Result<()> {
    let (Some(item), Some(table)) = (write.item_id.as_deref(), write.table.as_deref()) else {
        return Ok(());
    };
    let now = store::now_millis();
    let_go_of_old(conn, now)?;
    let undoes = undos::undone_batch(write);
    let ord: i64 = conn.query_row_cached(
        "SELECT COALESCE(MAX(ord), 0) + 1 FROM row_receipts",
        [],
        |row| row.get(0),
    )?;
    for (id, (mut effect, fingerprint, idle)) in effects(write, results) {
        // One that changed nothing is no loss of its own: it only lies over an earlier answer, and takes in one like it, so a value saved again and again adds no more.
        if idle {
            let Some((write_id, batch, before)) = last_answer(conn, item, table, &id)? else {
                continue;
            };
            if batch.is_empty() {
                conn.prepare_cached("DELETE FROM row_receipts WHERE write_id = ?1 AND id = ?2")?
                    .execute([&write_id, &id])?;
                effect = before.then(effect);
            }
        }
        let (batch, seen) = if idle { ("", true) } else { (batch, seen) };
        let (patch, whole) = match &effect {
            Effect::Patch(set) => (Some(number::object(set)), None),
            Effect::Put(row) => (
                None,
                row.as_ref().filter(|_| idle || !seen).map(number::object),
            ),
            Effect::Delete => (None, None),
        };
        conn.prepare_cached(
            "INSERT INTO row_receipts
               (write_id, item_id, name, id, batch, at, removal, answered_at, seen, fingerprint,
                patch, ord, undoes, whole)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
             ON CONFLICT (write_id, id) DO UPDATE SET
               batch = excluded.batch, at = excluded.at, removal = excluded.removal,
               answered_at = excluded.answered_at, seen = excluded.seen,
               fingerprint = excluded.fingerprint, patch = excluded.patch, ord = excluded.ord,
               undoes = excluded.undoes, whole = excluded.whole, passed = 0",
        )?
        .execute(params![
            write.id,
            item,
            table,
            id,
            batch,
            at,
            effect == Effect::Delete,
            now,
            seen,
            fingerprint,
            patch,
            ord,
            undoes,
            whole
        ])?;
    }
    conn.prepare_cached("UPDATE rows_laid SET at = ?2 WHERE batch = ?1")?
        .execute(params![batch, at])?;
    Ok(())
}

/// An event naming no receipt may come before its answer, so it is kept as seen while a row write to the table awaits one.
pub(crate) fn seen_by(conn: &Connection, event: &RowsEvent) -> Result<()> {
    let (item, table, batch) = (event.item.id.as_str(), event.table.as_str(), &event.batch);
    let receipts = conn
        .prepare_cached("UPDATE row_receipts SET seen = 1, whole = NULL WHERE batch = ?1")?
        .execute([batch])?;
    if receipts == 0 {
        row_writes::seen_first(conn, item, table, batch)?;
        aside::let_go_changed(conn, event)?;
    }
    if marked(conn, item, table)?.is_none() {
        return let_go_replaced(conn, Some((item, table)));
    }
    for row in event.rows.iter().filter(|row| row.deleted) {
        conn.prepare_cached("DELETE FROM held_rows WHERE item_id = ?1 AND name = ?2 AND id = ?3")?
            .execute(params![item, table, row.id])?;
    }
    Ok(())
}

/// Whether an answered row write that changed something, or one that waits for its answer, has no event that shows it.
pub(crate) fn any_unshown(conn: &Connection) -> Result<bool> {
    Ok(conn.query_row_cached(
        &format!(
            "SELECT EXISTS (SELECT 1 FROM row_receipts WHERE seen = 0)
                 OR EXISTS (SELECT 1 FROM queue q WHERE q.kind = 'write_rows' AND {})",
            row_writes::UNANSWERED
        ),
        [],
        |row| row.get(0),
    )?)
}

/// The rows each kept answer names, and the items of the row writes that wait for one: of any other event, [`seen_by`] has nothing to record.
pub(crate) fn asked_of_the_log(conn: &Connection) -> Result<HashSet<String>> {
    Ok(conn
        .prepare_cached(&format!(
            "SELECT id FROM row_receipts
             UNION SELECT q.item_id FROM queue q WHERE q.kind = 'write_rows' AND {}",
            row_writes::UNANSWERED
        ))?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn names_any(asked: &HashSet<String>, event: &RowsEvent) -> bool {
    asked.contains(&event.item.id) || event.rows.iter().any(|row| asked.contains(&row.id))
}

fn let_go_of_old(conn: &Connection, now: i64) -> Result<()> {
    conn.prepare_cached(&format!(
        "DELETE FROM row_receipts WHERE {} AND NOT {}",
        not_kept("row_receipts", 1),
        compared("row_receipts")
    ))?
    .execute([shown_floor(now)])?;
    Ok(())
}

/// A restore was found, and the table waits for the comparison that judges the receipt.
fn compared(receipt: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM held_tables h
                  WHERE h.item_id = {receipt}.item_id AND h.name = {receipt}.name AND h.restored = 1)"
    )
}

/// A kept answer to a write of this device to a row.
struct Receipt {
    id: String,
    batch: String,
    at: String,
    answered_at: i64,
    seen: bool,
    /// A hydration took the place of the cursor since, so no stream shows the write.
    passed: bool,
    effect: Effect,
    fingerprint: Option<String>,
    undoes: Option<String>,
}

impl Receipt {
    /// The server answered that the write changed nothing of the row, so it made no batch of it.
    fn idle(&self) -> bool {
        self.batch.is_empty()
    }
}

/// One that does not read is the whole row the copy holds.
fn stored(removal: bool, patch: Option<String>, whole: Option<String>) -> Effect {
    let object = |text: Option<String>| match serde_json::from_str(&text?).ok()? {
        Value::Object(values) => Some(values),
        _ => None,
    };
    match (removal, object(patch)) {
        (true, _) => Effect::Delete,
        (false, Some(patch)) => Effect::Patch(patch),
        (false, None) => Effect::Put(object(whole)),
    }
}

/// The write, the batch and the effect of the last answer kept of a row.
fn last_answer(
    conn: &Connection,
    item: &str,
    table: &str,
    id: &str,
) -> Result<Option<(String, String, Effect)>> {
    Ok(conn
        .query_row_cached(
            "SELECT write_id, batch, removal, patch, whole FROM row_receipts
              WHERE item_id = ?1 AND name = ?2 AND id = ?3
              ORDER BY ord DESC, answered_at DESC LIMIT 1",
            params![item, table, id],
            |row| {
                let effect = stored(row.get(2)?, row.get(3)?, row.get(4)?);
                Ok((row.get(0)?, row.get(1)?, effect))
            },
        )
        .optional()?)
}

/// Those of each row together, in the order the server answered them.
fn receipts(conn: &Connection, item: &str, table: &str) -> Result<Vec<Receipt>> {
    let mut query = conn.prepare_cached(&format!(
        "SELECT id, batch, at, answered_at, seen, passed, fingerprint, undoes, removal, patch, whole
           FROM row_receipts
          WHERE item_id = ?1 AND name = ?2 AND ({} OR {})
          ORDER BY id, ord, answered_at",
        kept("row_receipts", 3),
        compared("row_receipts")
    ))?;
    let floor = shown_floor(store::now_millis());
    let mut rows = query.query(params![item, table, floor])?;
    let mut receipts = Vec::new();
    while let Some(row) = rows.next()? {
        receipts.push(Receipt {
            id: row.get(0)?,
            batch: row.get(1)?,
            at: row.get(2)?,
            answered_at: row.get(3)?,
            seen: row.get(4)?,
            passed: row.get(5)?,
            fingerprint: row.get(6)?,
            undoes: row.get(7)?,
            effect: stored(row.get(8)?, row.get(9)?, row.get(10)?),
        });
    }
    Ok(receipts)
}

/// What the writes the server lost left of a row, with what the last of them was answered.
struct Outcome {
    effect: Effect,
    fingerprint: Option<String>,
    at: String,
    proven: bool,
}

impl Outcome {
    fn of(last: &Receipt, effect: Effect, says: Logged) -> Self {
        Self {
            effect,
            fingerprint: last.fingerprint.clone(),
            at: last.at.clone(),
            proven: says == Logged::Lost,
        }
    }
}

/// The answers of one row without each batch an undo took back, where the row stood as that batch left it (`tables/undo-conflict`).
fn standing<'a>(row: &'a [Receipt], says: &impl Fn(&Receipt) -> Logged) -> Vec<&'a Receipt> {
    struct Step<'a> {
        /// The batch the row stood as before and after.
        stood: Option<&'a str>,
        stands: Option<&'a str>,
        /// What stood before it: this many of those standing, then those it took off.
        under: usize,
        taken: Vec<&'a Receipt>,
    }
    let mut standing: Vec<&Receipt> = Vec::new();
    let mut steps: HashMap<&str, Step<'_>> = HashMap::new();
    let mut stands: Option<&str> = None;
    for one in row {
        if one.idle() {
            standing.push(one);
            continue;
        }
        let batch = one.batch.as_str();
        let undone = one.undoes.as_deref();
        // A write that names itself was undone as having changed nothing.
        if undone == Some(batch) {
            continue;
        }
        let step = undone.and_then(|undone| steps.get(undone));
        let step = step.filter(|step| step.stands == stands);
        let says_of = |batch: &str| row.iter().find(|one| one.batch == batch).map(says);
        let takes_back = match says(one) {
            Logged::Held => true,
            Logged::Lost => undone.and_then(says_of) == Some(Logged::Lost),
            Logged::Unsaid => false,
        };
        let mut next = Step {
            stood: stands,
            stands: match (undone, step) {
                (None, _) => Some(batch),
                (_, Some(step)) => step.stood,
                // Of another client's batch, or one a restored server took back from under this device's later ones.
                (_, None) => stands,
            },
            under: standing.len(),
            taken: Vec::new(),
        };
        match step {
            Some(step) if takes_back => {
                next.under = step.under;
                next.taken = standing.split_off(step.under);
                standing.extend(&step.taken);
            }
            None if undone.is_some() && says(one) == Logged::Held => {}
            _ => standing.push(one),
        }
        stands = next.stands;
        steps.entry(batch).or_insert(next);
    }
    standing
}

/// `device/restored-rows-final`, of the answers of one row.
fn lost_of(row: &[Receipt], says: impl Fn(&Receipt) -> Logged) -> Option<Outcome> {
    let mut lost: Option<Outcome> = None;
    for one in standing(row, &says) {
        if one.idle() {
            lost = lost.map(|lost| {
                let effect = lost.effect.then(one.effect.clone());
                Outcome { effect, ..lost }
            });
            continue;
        }
        let says = says(one);
        if says == Logged::Held {
            lost = lost.and_then(|lost| {
                let effect = lost.effect.under(&one.effect)?;
                Some(Outcome { effect, ..lost })
            });
            continue;
        }
        let effect = match &one.effect {
            // A restored server can have answered it, so the copy says what it left.
            Effect::Put(_) if one.undoes.is_some() && says == Logged::Unsaid => Effect::Put(None),
            effect => effect.clone(),
        };
        let effect = match lost {
            Some(lost) => lost.effect.then(effect),
            None => effect,
        };
        lost = Some(Outcome::of(one, effect, says));
    }
    lost
}

fn marked(conn: &Connection, item: &str, table: &str) -> Result<Option<bool>> {
    Ok(conn
        .query_row_cached(
            "SELECT restored FROM held_tables WHERE item_id = ?1 AND name = ?2",
            params![item, table],
            |row| row.get(0),
        )
        .optional()?)
}

pub(crate) fn fold(
    conn: &Connection,
    write: &QueuedWrite,
    at: Option<&str>,
    results: &[Value],
) -> Result<()> {
    let (Some(item), Some(table)) = (write.item_id.as_deref(), write.table.as_deref()) else {
        return Ok(());
    };
    let marked = marked(conn, item, table)?;
    if marked != Some(true) {
        aside::take_answer(conn, write, (item, table), at, results)?;
    }
    undos::found_unchanged(conn, write, item, table, results)?;
    if marked.is_none()
        && !conn
            .prepare_cached("SELECT 1 FROM held_rows WHERE item_id = ?1 AND name = ?2 LIMIT 1")?
            .exists(params![item, table])?
    {
        return Ok(());
    }
    let held = |id: &str| -> Result<Option<row_writes::RowText>> {
        Ok(conn
            .query_row_cached(
                "SELECT body, withheld, updated_at FROM held_rows
                  WHERE item_id = ?1 AND name = ?2 AND id = ?3",
                params![item, table, id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?)
    };
    let set = |id: &str, row: Option<row_writes::RowText>| -> Result<()> {
        // An unmarked table keeps only the rows `hold_replaced` set aside.
        if marked.is_none() && held(id)?.is_none() {
            return Ok(());
        }
        match row {
            Some((body, withheld, updated_at)) => conn
                .prepare_cached(
                    "INSERT INTO held_rows (item_id, name, id, body, withheld, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT (item_id, name, id) DO UPDATE SET
                       body = excluded.body, withheld = excluded.withheld,
                       updated_at = excluded.updated_at",
                )?
                .execute(params![item, table, id, body, withheld, updated_at])?,
            None => conn
                .prepare_cached(
                    "DELETE FROM held_rows WHERE item_id = ?1 AND name = ?2 AND id = ?3",
                )?
                .execute(params![item, table, id])?,
        };
        Ok(())
    };
    if write.kind == WriteKind::UndoRows {
        for result in results {
            let Some(id) = result.get("id").and_then(Value::as_str) else {
                continue;
            };
            match (
                result.get("outcome").and_then(Value::as_str),
                result.get("values"),
            ) {
                (Some("created" | "replaced"), Some(Value::Object(values))) => set(
                    id,
                    Some((
                        number::object(values),
                        None,
                        at.unwrap_or_default().to_string(),
                    )),
                )?,
                (Some("unchanged"), _) => {}
                _ => set(id, None)?,
            }
        }
        return Ok(());
    }
    let ops = row_writes::queued_ops(&write.body)?;
    if results.is_empty() {
        let ids: BTreeSet<&str> = ops.iter().map(Op::id).collect();
        for id in ids {
            if let Some(row) = held(id)? {
                set(id, row_writes::laid_on(Some(row), &ops, id, None)?)?;
            }
        }
        return Ok(());
    }
    for (op, result) in ops.iter().zip(results) {
        let id = op.id();
        let row = match (op, result.get("outcome").and_then(Value::as_str)) {
            (Op::Put { .. }, Some("unchanged")) => None,
            (_, Some("created" | "replaced" | "patched" | "deleted")) => {
                row_writes::laid_on(held(id)?, std::slice::from_ref(op), id, at)?
            }
            _ => row_writes::laid_on(held(id)?, std::slice::from_ref(op), id, None)?,
        };
        set(id, row)?;
    }
    Ok(())
}

/// Waits until the rows set aside are compared, so the kept writes go ahead of it (`device/restored-rows-held`).
pub(crate) fn holds_back(conn: &Connection, write: &QueuedWrite) -> Result<bool> {
    if !write.kind.rows() {
        return Ok(false);
    }
    let (Some(item), Some(table)) = (write.item_id.as_deref(), write.table.as_deref()) else {
        return Ok(false);
    };
    let held = conn
        .query_row_cached(
            "SELECT 1 FROM held_tables h
              WHERE h.item_id = ?1 AND h.name = ?2
                AND NOT EXISTS (
                  SELECT 1 FROM items i WHERE i.id = h.item_id AND i.state = 'trashed')
                AND NOT EXISTS (
                  SELECT 1 FROM item_tables t
                   WHERE t.item_id = h.item_id AND t.name = h.name AND t.state = 'online')",
            params![item, table],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    Ok(held && store::unsent(conn, &write.id)?)
}

/// A new predecessor still goes first after release clears its reason.
pub(crate) fn kept_ahead(
    conn: &Connection,
    write: &QueuedWrite,
    read: impl Fn(&str) -> bool,
) -> Result<bool> {
    if !write.kind.rows() {
        return Ok(false);
    }
    let mut query = conn.prepare_cached(
        "SELECT k.id, k.verdict, k.reason FROM queue w JOIN queue k
           ON k.item_id = w.item_id AND k.row_table = w.row_table AND k.seq < w.seq
        WHERE w.id = ?1 AND w.sent = 0 AND k.sent = 0 AND k.kind IN (?2, ?3)
          AND (k.verdict IS NULL OR k.verdict IN (?4, ?5))",
    )?;
    let ahead = query.query_map(
        params![
            write.id,
            WriteKind::WriteRows.as_str(),
            WriteKind::UndoRows.as_str(),
            Verdict::Blocked.as_str(),
            Verdict::Dead.as_str(),
        ],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        },
    )?;
    for ahead in ahead {
        let (id, verdict, reason) = ahead?;
        let kept = verdict.as_deref() == Some(Verdict::Blocked.as_str())
            && reason.as_deref() == Some(BlockedReason::ServerRestored.as_str());
        if kept || !read(&id) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether `server` is a time before `at`. A time that does not read orders
/// nothing, so it is never taken as a loss.
fn earlier(server: &str, at: &str) -> bool {
    match (marfa_rules::time::read(server), marfa_rules::time::read(at)) {
        (Ok(server), Ok(at)) => server < at,
        _ => false,
    }
}

fn off_shape() -> CoreError {
    CoreError::Decoding("a page of table rows".into())
}

/// Answers whether the server has lost a receipted change or removal (`device/expire-rows-lost`); a table whose read says nothing of it has its receipts let go.
/// `marks` keeps what the read shows, for a check whose cursor is past the writes.
pub(crate) fn lost(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    before: i64,
    marks: bool,
) -> Result<bool> {
    let tables: Vec<(String, String)> = core
        .conn()?
        .prepare_cached(
            "SELECT DISTINCT item_id, name FROM row_receipts
              WHERE seen = 0 AND answered_at < ?1 ORDER BY item_id, name",
        )?
        .query_map([before], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    // Batches whose table waits for a comparison, which judges them.
    let mut waiting: Vec<String> = Vec::new();
    let mut held: Vec<(String, String, String)> = Vec::new();
    for (item, table) in tables {
        crate::catch_up::refuse_if_stopped(stop)?;
        let (kept, marked) = {
            let conn = core.conn()?;
            let marked = marked(&conn, &item, &table)?;
            (receipts(&conn, &item, &table)?, marked)
        };
        let unshown = |receipt: &&Receipt| !receipt.seen && receipt.answered_at < before;
        let asked: Vec<&Receipt> = kept.iter().filter(unshown).collect();
        if marked == Some(true) {
            waiting.extend(asked.iter().map(|receipt| receipt.batch.clone()));
            continue;
        }
        let log = batches::read(http, stop, &item, &table, &asked)?;
        if asked.iter().any(|one| log.says(&one.batch) == Logged::Lost) {
            return Ok(true);
        }
        held.extend(
            asked
                .iter()
                .filter(|one| log.says(&one.batch) == Logged::Held)
                .map(|one| (item.clone(), table.clone(), one.batch.clone())),
        );
        let unsaid = |receipt: &&Receipt| log.says(&receipt.batch) == Logged::Unsaid;
        // The log's replay began after a hydration that passed a write, so the row alone says nothing of it.
        if marked.is_some() {
            let passed = asked.iter().filter(|one| one.passed && unsaid(one));
            waiting.extend(passed.map(|receipt| receipt.batch.clone()));
        }
        // Only a row's last answer says what the server holds now.
        let last: Vec<&Receipt> = kept
            .chunk_by(|one, next| one.id == next.id)
            .filter_map(|row| row.iter().rfind(|one| !one.idle()))
            .filter(|one| unshown(one) && !one.passed && unsaid(one))
            .collect();
        match rows_lost(core, http, &item, &table, &last)? {
            Some(true) => return Ok(true),
            Some(false) => {}
            None if marks => {
                core.conn()?.execute(
                    "DELETE FROM row_receipts
                      WHERE item_id = ?1 AND name = ?2 AND answered_at < ?3",
                    params![item, table, before],
                )?;
            }
            None => {}
        }
    }
    if marks {
        // Also an unseen receipt a later one of the same row superseded, which the read above skips.
        let mut conn = core.conn()?;
        let tx = conn.transaction()?;
        tx.prepare_cached(
            "UPDATE row_receipts SET seen = 1, whole = NULL
              WHERE seen = 0 AND answered_at < ?1
                AND batch NOT IN (SELECT value FROM json_each(?2))",
        )?
        .execute(params![before, serde_json::to_string(&waiting)?])?;
        // Their events are behind the cursor, so no later one takes them off the rows.
        for (item, table, batch) in &held {
            row_writes::release_batch(&tx, item, table, batch)?;
        }
        let_go_replaced(&tx, None)?;
        tx.commit()?;
    }
    Ok(false)
}

/// Whether the server's rows lack what these answers gave; `None` where the read says nothing of them.
fn rows_lost(
    core: &Core,
    http: &Http,
    item: &str,
    table: &str,
    asked: &[&Receipt],
) -> Result<Option<bool>> {
    if asked.is_empty() {
        return Ok(Some(false));
    }
    let ids: Vec<String> = asked.iter().map(|receipt| receipt.id.clone()).collect();
    let mut held: HashMap<String, (Option<String>, Option<String>)> = HashMap::new();
    let fetch = |params: &crate::tables::Params<'_>| http.table_rows(item, table, params, None);
    let read = crate::tables::read_named_or(
        core,
        item,
        table,
        &ids,
        off_shape,
        &fetch,
        &mut |id, row| {
            let text = |key: &str| row.get(key).and_then(Value::as_str).map(str::to_string);
            held.insert(id, (text("updated_at"), text("fingerprint")));
        },
    );
    let Some(there) = crate::restored::heard(read)? else {
        return Ok(None);
    };
    Ok(Some(asked.iter().any(|receipt| {
        // `device/expire-rows-lost`; a receipt kept with no fingerprint is judged by time (`device/fingerprint-missing-compared`).
        match (receipt.effect == Effect::Delete, held.get(&receipt.id)) {
            (false, None) => true,
            (false, Some((at, print))) => match &receipt.fingerprint {
                Some(own) => print.as_ref() != Some(own),
                None => at.as_deref().is_some_and(|at| earlier(at, &receipt.at)),
            },
            (true, Some(_)) => there,
            (true, None) => false,
        }
    })))
}

/// What the change log says of the writes a comparison of the table is to judge, for a fill about to make it whole.
pub(crate) fn judged(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    item: &str,
    table: &str,
) -> Result<Log> {
    let (marked, kept) = {
        let conn = core.conn()?;
        match marked(&conn, item, table)? {
            Some(restored) => (restored, receipts(&conn, item, table)?),
            None => (false, Vec::new()),
        }
    };
    let asked: Vec<&Receipt> = kept
        .iter()
        .filter(|one| !one.idle() && (marked || !one.seen))
        .collect();
    batches::read(http, stop, item, table, &asked)
}

/// For a hydration that ends: no stream shows what it passed, so only the change log judges it from now on.
pub(crate) fn passed(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "UPDATE row_receipts SET passed = 1 WHERE seen = 0;
         DELETE FROM held_rows WHERE NOT EXISTS (
           SELECT 1 FROM held_tables h
            WHERE h.item_id = held_rows.item_id AND h.name = held_rows.name);",
    )?;
    Ok(())
}

pub(crate) fn forget(conn: &Connection) -> Result<()> {
    conn.execute("DELETE FROM row_receipts", [])?;
    aside::forget(conn)?;
    release(conn)
}

pub(crate) fn release(conn: &Connection) -> Result<()> {
    conn.execute_batch("DELETE FROM held_rows; DELETE FROM held_tables;")?;
    Ok(())
}

/// Lets go of what no restore found set aside to compare; a table a restore set aside still waits for its fill.
pub(crate) fn release_unproven(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "DELETE FROM held_rows WHERE EXISTS (
           SELECT 1 FROM held_tables h
            WHERE h.item_id = held_rows.item_id AND h.name = held_rows.name AND h.restored = 0);
         DELETE FROM held_tables WHERE restored = 0;",
    )?;
    Ok(())
}

fn mark(conn: &Connection, item: &str, table: &str, restored: bool) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO held_tables (item_id, name, restored) VALUES (?1, ?2, ?3)
         ON CONFLICT (item_id, name) DO UPDATE SET restored = MAX(restored, excluded.restored)",
    )?
    .execute(params![item, table, restored])?;
    Ok(())
}

fn unmark(conn: &Connection, item: &str, table: &str) -> Result<()> {
    for from in ["held_rows", "held_tables"] {
        conn.prepare_cached(&format!(
            "DELETE FROM {from} WHERE item_id = ?1 AND name = ?2"
        ))?
        .execute(params![item, table])?;
    }
    Ok(())
}

fn hold_row(conn: &Connection, item: &str, table: &str, id: &str) -> Result<()> {
    if let Some((body, withheld, updated_at)) = row_writes::answered(conn, item, table, id)? {
        conn.prepare_cached(
            "INSERT OR IGNORE INTO held_rows (item_id, name, id, body, withheld, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?
        .execute(params![item, table, id, body, withheld, updated_at])?;
    }
    Ok(())
}

/// Whether the copy holds rows of a table to set aside; `None` for a table no fill compares.
fn holdable(conn: &Connection, item: &str, table: &str) -> Result<Option<bool>> {
    // An owed table holds rows where an upgrade owes it.
    let rows: Option<bool> = conn
        .query_row_cached(
            &format!(
                "SELECT t.state IN ('filling', 'whole') OR t.rows > 0
               FROM item_tables t JOIN items i ON i.id = t.item_id
              WHERE t.item_id = ?1 AND t.name = ?2 AND t.state <> 'online'
                AND i.type NOT LIKE 'system.%'
                AND (NOT (i.read_only OR i.read_only_marked)
                     OR EXISTS (SELECT 1 FROM row_receipts r
                                 WHERE r.item_id = ?1 AND r.name = ?2 AND {})
                     OR EXISTS (SELECT 1 FROM queue q
                                 WHERE q.item_id = ?1 AND q.row_table = ?2
                                   AND q.kind IN ('write_rows', 'undo_rows')
                                   AND (q.verdict IS NULL OR q.verdict IN ('blocked', 'dead'))))",
                kept("r", 3)
            ),
            params![item, table, shown_floor(store::now_millis())],
            |row| row.get(0),
        )
        .optional()?;
    if !store::untaken_creates_for_item(conn, item)?.is_empty() {
        return Ok(None);
    }
    // One the copy dropped with its type or its item is compared if it comes back.
    let held = conn
        .prepare_cached("SELECT 1 FROM item_tables WHERE item_id = ?1 AND name = ?2")?
        .exists(params![item, table])?;
    Ok(rows.or((!held).then_some(false)))
}

/// A row already set aside stays as it was first set aside (`device/restored-rows-kept`).
pub(crate) fn hold_copy(conn: &Connection) -> Result<()> {
    let now = store::now_millis();
    let_go_of_old(conn, now)?;
    let shown = shown_floor(now);
    let tables: Vec<(String, String)> = conn
        .prepare(&format!(
            "SELECT item_id, name FROM item_tables WHERE state IN ('filling', 'whole') OR rows > 0
             UNION
             SELECT r.item_id, r.name FROM row_receipts r
               JOIN item_tables t ON t.item_id = r.item_id AND t.name = r.name
              WHERE {}",
            kept("r", 1)
        ))?
        .query_map([shown], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (item, table) in tables {
        let Some(rows) = holdable(conn, &item, &table)? else {
            continue;
        };
        mark(conn, &item, &table, true)?;
        if !rows {
            continue;
        }
        for id in row_writes::laid_or_beneath(conn, &item, &table)? {
            hold_row(conn, &item, &table, &id)?;
        }
        conn.prepare_cached(&format!(
            "INSERT OR IGNORE INTO held_rows (item_id, name, id, body, withheld, updated_at)
             SELECT r.item_id, r.name, r.id, r.body, r.withheld, r.updated_at FROM table_rows r
              WHERE r.item_id = ?1 AND r.name = ?2
                AND NOT EXISTS (SELECT 1 FROM rows_laid l
                                 WHERE l.item_id = r.item_id AND l.name = r.name AND l.id = r.id)
                AND NOT EXISTS (SELECT 1 FROM rows_beneath b
                                 WHERE b.item_id = r.item_id AND b.name = r.name AND b.id = r.id)
                AND (NOT EXISTS (SELECT 1 FROM items i WHERE i.id = r.item_id AND (i.read_only OR i.read_only_marked))
                     OR EXISTS (SELECT 1 FROM row_receipts c
                                 WHERE c.item_id = r.item_id AND c.name = r.name AND c.id = r.id
                                   AND {}))",
            kept("c", 3)
        ))?
        .execute(params![item, table, shown])?;
    }
    forget_uncompared(conn)
}

/// Lets go of the receipts of each table that waits for no comparison: the restore was told, and found again by them it would never end.
fn forget_uncompared(conn: &Connection) -> Result<()> {
    conn.execute(
        "UPDATE row_receipts SET seen = 1, whole = NULL
          WHERE seen = 0 AND NOT EXISTS (
            SELECT 1 FROM held_tables h
             WHERE h.item_id = row_receipts.item_id AND h.name = row_receipts.name)",
        [],
    )?;
    Ok(())
}

/// Lets go of each table, or the one `only` names, marked with no restore found that no fill will compare: the copy never dropped its rows, and an event or a read has shown each write to it (`device/set-aside-let-go`).
pub(crate) fn let_go_shown(conn: &Connection, only: Option<(&str, &str)>) -> Result<()> {
    let named = match only {
        Some(_) => "h.item_id = ?1 AND h.name = ?2 AND",
        None => "",
    };
    let shown: Vec<(String, String)> = conn
        .prepare_cached(&format!(
            "SELECT h.item_id, h.name FROM held_tables h
               JOIN item_tables t ON t.item_id = h.item_id AND t.name = h.name
              WHERE {named} h.restored = 0 AND t.state = 'whole'
                AND NOT EXISTS (SELECT 1 FROM row_receipts r
                                 WHERE r.item_id = h.item_id AND r.name = h.name AND r.seen = 0)"
        ))?
        .query_map(aside::of(only), |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (item, table) in shown {
        unmark(conn, &item, &table)?;
    }
    Ok(())
}

/// Lets go of each row [`hold_replaced`] set aside that no unshown write put or patched. It runs in the step that marks a write shown: a later write laid on a row left over would keep it.
fn let_go_replaced(conn: &Connection, only: Option<(&str, &str)>) -> Result<()> {
    let named = match only {
        Some(_) => "h.item_id = ?1 AND h.name = ?2 AND",
        None => "",
    };
    conn.prepare_cached(&format!(
        "DELETE FROM held_rows AS h
          WHERE {named} NOT EXISTS (SELECT 1 FROM held_tables t
                                     WHERE t.item_id = h.item_id AND t.name = h.name)
            AND NOT EXISTS (SELECT 1 FROM row_receipts r
                             WHERE r.item_id = h.item_id AND r.name = h.name AND r.id = h.id
                               AND r.seen = 0 AND r.removal = 0)"
    ))?
    .execute(aside::of(only))?;
    Ok(())
}

/// Before `ids` of a table are replaced by a read of them. The row an unshown write put or patched goes to `held_rows` with its table unmarked, so no other row write waits.
pub(crate) fn hold_replaced(
    conn: &Connection,
    item: &str,
    table: &str,
    ids: &[String],
) -> Result<()> {
    aside::hold_replaced(conn, item, table, ids)?;
    for id in ids {
        let unshown = conn
            .prepare_cached(
                "SELECT 1 FROM row_receipts
                  WHERE item_id = ?1 AND name = ?2 AND id = ?3 AND seen = 0 AND removal = 0",
            )?
            .exists(params![item, table, id])?;
        if unshown {
            hold_row(conn, item, table, id)?;
        }
    }
    Ok(())
}

/// Sets rows aside with no comparison owed (`device/rows-answered-since-hydration`).
pub(crate) fn hold_apart(conn: &Connection, only: Option<(&str, &str)>) -> Result<()> {
    let_go_shown(conn, only)?;
    aside::hold(conn, only)
}

/// Keeps what the server may have lost of the rows a clear of the copy, or of the table `only` names, would take (`device/restored-checked-before-clear`, `device/shown-rows-set-aside`).
pub(crate) fn hold_named(conn: &Connection, only: Option<(&str, &str)>) -> Result<()> {
    hold_apart(conn, only)?;
    let mut named: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    let mut query = conn.prepare_cached(
        "SELECT DISTINCT item_id, name, CASE removal WHEN 0 THEN id END FROM row_receipts
          WHERE seen = 0 AND (?1 IS NULL OR (item_id = ?1 AND name = ?2))",
    )?;
    let rows = query.query_map(
        params![only.map(|only| only.0), only.map(|only| only.1)],
        |row| Ok(((row.get(0)?, row.get(1)?), row.get(2)?)),
    )?;
    for row in rows {
        let (table, put): (_, Option<String>) = row?;
        named.entry(table).or_default().extend(put);
    }
    for ((item, table), put) in named {
        let Some(rows) = holdable(conn, &item, &table)? else {
            continue;
        };
        mark(conn, &item, &table, false)?;
        for id in put.iter().filter(|_| rows) {
            hold_row(conn, &item, &table, id)?;
        }
    }
    Ok(())
}

pub(crate) fn hold_unseen(
    conn: &Connection,
    other_reach: Option<&crate::reach::Readable>,
) -> Result<()> {
    let named: Vec<(String, String, Option<String>)> = conn
        .prepare(
            "SELECT DISTINCT r.item_id, r.name, items.type FROM row_receipts r
               LEFT JOIN items ON items.id = r.item_id
              WHERE r.seen = 0",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    if let Some(reach) = other_reach {
        let_go_unread(conn, reach)?;
    }
    for (item, table, item_type) in named {
        if let (Some(reach), Some(item_type)) = (other_reach, item_type.as_deref())
            && !reach.reads_type(item_type)
        {
            continue;
        }
        if holdable(conn, &item, &table)?.is_some() {
            crate::tables::owe_table(conn, &item, &table)?;
        }
    }
    Ok(())
}

// An expiry held every table its receipts name, before the new reach was known.
fn let_go_unread(conn: &Connection, reach: &crate::reach::Readable) -> Result<()> {
    let held: Vec<(String, String, String)> = conn
        .prepare(
            "SELECT h.item_id, h.name, items.type FROM held_tables h
               JOIN items ON items.id = h.item_id
              WHERE h.restored = 0",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (item, table, item_type) in held {
        if reach.reads_type(&item_type) {
            continue;
        }
        unmark(conn, &item, &table)?;
    }
    Ok(())
}

/// Lets go of each row an expiry set aside that the log has since shown every receipt of.
pub(crate) fn let_go_seen(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "DELETE FROM held_rows
          WHERE EXISTS (SELECT 1 FROM held_tables h
                         WHERE h.item_id = held_rows.item_id AND h.name = held_rows.name
                           AND h.restored = 0)
            AND NOT EXISTS (SELECT 1 FROM row_receipts r
                             WHERE r.item_id = held_rows.item_id AND r.name = held_rows.name
                               AND r.id = held_rows.id AND r.seen = 0);
         DELETE FROM held_tables
          WHERE restored = 0
            AND NOT EXISTS (SELECT 1 FROM row_receipts r
                             WHERE r.item_id = held_tables.item_id AND r.name = held_tables.name
                               AND r.seen = 0);",
    )?;
    Ok(())
}

pub(crate) fn let_go_unheld(conn: &Connection) -> Result<()> {
    aside::let_go_unheld(conn)?;
    let unheld = |row: &str| {
        format!(
            "NOT EXISTS (SELECT 1 FROM item_tables t
                          WHERE t.item_id = {row}.item_id AND t.name = {row}.name
                            AND t.state <> 'online')
             AND NOT EXISTS (SELECT 1 FROM queue q
                              WHERE q.item_id = {row}.item_id AND q.kind = 'create_item'
                                AND (q.verdict IS NULL OR q.verdict IN ('blocked', 'dead')))"
        )
    };
    // As `forget_uncompared`, for a table no longer to be compared.
    conn.execute(
        &format!(
            "UPDATE row_receipts SET seen = 1, whole = NULL WHERE seen = 0 AND {} AND {}",
            compared("row_receipts"),
            unheld("row_receipts")
        ),
        [],
    )?;
    for table in ["held_rows", "held_tables"] {
        conn.execute(&format!("DELETE FROM {table} WHERE {}", unheld(table)), [])?;
    }
    Ok(())
}

struct ServerRow {
    values: Map<String, Value>,
    withheld: bool,
    updated_at: String,
    version: Option<i64>,
}

fn server_row(conn: &Connection, item: &str, table: &str, id: &str) -> Result<Option<ServerRow>> {
    let stored: Option<(String, Option<String>, String, Option<i64>)> = conn
        .query_row_cached(
            "SELECT body, withheld, updated_at, version FROM table_rows
              WHERE item_id = ?1 AND name = ?2 AND id = ?3",
            params![item, table, id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    stored
        .map(|(body, withheld, updated_at, version)| {
            Ok(ServerRow {
                values: object_of(&body)?,
                withheld: withholds(withheld.as_deref())?,
                updated_at,
                version,
            })
        })
        .transpose()
}

fn object_of(body: &str) -> Result<Map<String, Value>> {
    match serde_json::from_str(body)? {
        Value::Object(values) => Ok(values),
        _ => Err(CoreError::Store("a held row is not an object".into())),
    }
}

fn withholds(withheld: Option<&str>) -> Result<bool> {
    Ok(withheld
        .map(serde_json::from_str::<Vec<String>>)
        .transpose()?
        .is_some_and(|withheld| !withheld.is_empty()))
}

/// Where the server's row holds what the final outcome leaves: no row for a delete, the whole row for a put, each column a patch sets at its value. The last answer's fingerprint proves only the row that answer left, never what earlier writes composed with it set. A withheld row shows none, and an answer kept with no fingerprint is judged by time where the change log says nothing of it (`device/fingerprint-missing-compared`).
fn shows(
    outcome: &Outcome,
    held: Option<&row_writes::RowText>,
    server: Option<&ServerRow>,
) -> Result<bool> {
    let row = match (&outcome.effect, server) {
        (Effect::Delete, server) => return Ok(server.is_none()),
        (_, None) => return Ok(false),
        (_, Some(row)) if row.withheld => return Ok(false),
        (_, Some(row)) => row,
    };
    if outcome.fingerprint.is_none() && !outcome.proven {
        return Ok(!earlier(&row.updated_at, &outcome.at));
    }
    Ok(match &outcome.effect {
        Effect::Patch(set) => set.iter().all(|(name, value)| match row.values.get(name) {
            Some(held) => number::same_value(value, held),
            None => value.is_null(),
        }),
        Effect::Put(Some(values)) => number::same_object(values, &row.values),
        _ => match held {
            Some((body, withheld, _)) if !withholds(withheld.as_deref())? => {
                number::same_object(&object_of(body)?, &row.values)
            }
            _ => false,
        },
    })
}

/// The write kept for a row and the base it is sent against (`device/restored-rows-release`); `None` where the copy holds no row to put back.
fn planned(
    id: &str,
    effect: Effect,
    copy: Option<&row_writes::RowText>,
    server: Option<&ServerRow>,
) -> Result<Option<(Op, kept_rows::Base)>> {
    let whole = copy.map(|(body, _, _)| object_of(body)).transpose()?;
    let partial = copy
        .map(|(_, withheld, _)| withholds(withheld.as_deref()))
        .transpose()?
        .unwrap_or(false);
    let base = match server {
        None => kept_rows::Base::default(),
        Some(row) => kept_rows::Base {
            version: row.version.unwrap_or(0),
            fingerprint: (!row.withheld).then(|| crate::fingerprints::of_row(&row.values)),
            expect: row.withheld.then(|| row.values.clone()),
            ..kept_rows::Base::default()
        },
    };
    let id = id.to_string();
    let op = match effect {
        Effect::Delete => Op::Delete { id, version: None },
        Effect::Patch(values) if !base.absent() => Op::Patch { id, values },
        Effect::Put(_) | Effect::Patch(_) => match &whole {
            Some(values) => Op::Put {
                id,
                values: values.clone(),
            },
            None => return Ok(None),
        },
    };
    let base = kept_rows::Base {
        whole,
        partial,
        ..base
    };
    Ok(Some((kept_rows::shaped(op, &base), base)))
}

/// For a table just filled whole from the server's rows alone, before the writes waiting on it are laid over them (`device/restored-rows-kept`). A row a write sent with no answer yet names is kept with that write laid on, so a put of it replaces nothing the write may have changed.
pub(crate) fn keep_lost(conn: &Connection, item: &str, table: &str, log: &Log) -> Result<()> {
    let Some(restored) = marked(conn, item, table)? else {
        return Ok(());
    };
    let mut held: BTreeMap<String, row_writes::RowText> = conn
        .prepare_cached(
            "SELECT id, body, withheld, updated_at FROM held_rows WHERE item_id = ?1 AND name = ?2",
        )?
        .query_map(params![item, table], |row| {
            Ok((row.get(0)?, (row.get(1)?, row.get(2)?, row.get(3)?)))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let receipts = receipts(conn, item, table)?;
    let says = |receipt: &Receipt| match receipt.seen && !restored {
        true => Logged::Held,
        false => log.says(&receipt.batch),
    };
    let mut plan: BTreeMap<String, (Op, kept_rows::Base)> = BTreeMap::new();
    let mut keep = |id: &str,
                    effect: Effect,
                    row: Option<row_writes::RowText>,
                    server: Option<ServerRow>|
     -> Result<bool> {
        let own = id.to_string();
        let lost = match effect.clone() {
            Effect::Put(Some(values)) => Some(Op::Put { id: own, values }),
            Effect::Patch(values) => Some(Op::Patch { id: own, values }),
            _ => None,
        };
        let waiting = row_writes::unanswered_ops(conn, item, table, id)?;
        // A delete can be refused with every write sent beside it.
        let refusable = waiting.iter().any(|op| matches!(op, Op::Delete { .. }));
        let effect = match effect {
            effect if server.is_none() || refusable => Some(effect),
            _ if waiting.iter().any(|op| matches!(op, Op::Put { .. })) => None,
            Effect::Patch(_) => waiting
                .iter()
                .try_fold(effect, |lost, later| lost.under(&later.into())),
            effect => Some(effect),
        };
        let Some(effect) = effect else {
            return Ok(false);
        };
        let ops: Vec<Op> = lost.into_iter().chain(waiting).collect();
        let row = row_writes::laid_on(row, &ops, id, None)?;
        let Some(kept) = planned(id, effect, row.as_ref(), server.as_ref())? else {
            return Ok(false);
        };
        aside::let_go(conn, item, table, id)?;
        plan.insert(id.to_string(), kept);
        Ok(true)
    };
    for row in receipts.chunk_by(|one, next| one.id == next.id) {
        let id = row[0].id.as_str();
        let copy = held.get(id).cloned();
        let server = server_row(conn, item, table, id)?;
        let lost = match lost_of(row, says) {
            Some(lost) => lost,
            None if server.is_some()
                || row
                    .iter()
                    .any(|one| !one.idle() && says(one) == Logged::Held) =>
            {
                continue;
            }
            // Undos took back all of it, which leaves the row they answered.
            None => {
                let last = &row[row.len() - 1];
                Outcome::of(last, last.effect.clone(), says(last))
            }
        };
        held.remove(id);
        if shows(&lost, copy.as_ref(), server.as_ref())? || !keep(id, lost.effect, copy, server)? {
            continue;
        }
        // The queue holds what they left now, so a second restore finds nothing more to keep of them.
        for one in row.iter().filter(|one| says(one) != Logged::Held) {
            conn.prepare_cached("DELETE FROM row_receipts WHERE id = ?1 AND batch = ?2")?
                .execute([id, &one.batch])?;
        }
    }
    for (id, row) in held.into_iter().filter(|_| restored) {
        if server_row(conn, item, table, &id)?.is_none() {
            keep(&id, Effect::Put(None), Some(row), None)?;
        }
    }
    for one in receipts.iter().filter(|one| one.passed && !one.seen) {
        if log.says(&one.batch) == Logged::Held {
            row_writes::release_batch(conn, item, table, &one.batch)?;
        }
    }
    conn.prepare_cached(
        "UPDATE row_receipts SET seen = seen OR passed, whole = CASE WHEN passed THEN NULL ELSE whole END
          WHERE item_id = ?1 AND name = ?2",
    )?
    .execute(params![item, table])?;
    // A put `device/restored-rows-absent-partial` keeps unsent goes alone, queued first so the
    // later kept write goes ahead of it and no other row waits on it.
    let (unsendable, sendable): (Vec<&(Op, kept_rows::Base)>, Vec<_>) = plan
        .values()
        .partition(|(_, base)| base.absent() && base.partial);
    for group in [unsendable, sendable] {
        let ops: Vec<Op> = group.iter().map(|(op, _)| op.clone()).collect();
        for write in row_writes::keep(conn, item, table, &ops)? {
            let named: Vec<String> = conn
                .prepare_cached("SELECT id FROM rows_laid WHERE write_id = ?1")?
                .query_map([&write], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for id in named {
                if let Some((_, base)) = plan.get(&id) {
                    kept_rows::record(conn, &write, &id, base, false)?;
                }
            }
        }
    }
    unmark(conn, item, table)
}

/// For a table the server does not have of the item, so it holds no row (`device/restored-rows-undeclared`).
pub(crate) fn keep_absent(conn: &Connection, item: &str, table: &str) -> Result<()> {
    if store::restored::in_folder(conn)? {
        return Ok(());
    }
    let log = Log::of_absent(&receipts(conn, item, table)?);
    keep_lost(conn, item, table, &log)
}

/// For a hydration that ends, of every item or of those in `only`: no fill will come to compare a table the catalog lacks.
pub(crate) fn keep_undeclared(
    conn: &Connection,
    catalog: &Catalog,
    only: Option<&[String]>,
) -> Result<()> {
    if store::restored::in_folder(conn)? {
        return Ok(());
    }
    let held: Vec<(String, String, String)> = conn
        .prepare_cached(
            "SELECT h.item_id, h.name, i.type FROM held_tables h JOIN items i ON i.id = h.item_id",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (item, table, type_id) in held {
        if only.is_none_or(|only| only.contains(&item))
            && !crate::tables::declares(conn, catalog, &type_id, &table)?
        {
            keep_lost(conn, &item, &table, &Log::default())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const BEFORE: &str = "2026-11-19T09:00:00.000Z";
    const TEN: &str = "2026-11-19T10:00:00.000Z";
    const LATER: &str = "2026-11-19T11:00:00.000Z";

    fn copy() -> Connection {
        let conn = store::testing::conn();
        store::upsert_item(
            &conn,
            &store::testing::note("item", "T", "", BEFORE),
            None,
            &marfa_rules::catalog::Indexing::default(),
        )
        .unwrap();
        conn.execute(
            "INSERT INTO item_tables (item_id, name, state) VALUES ('item', 'steps', 'whole')",
            [],
        )
        .unwrap();
        conn
    }

    fn row(conn: &Connection, id: &str, count: i64, at: &str) {
        let values = json!({ "count": count });
        crate::tables::hold_row(
            conn,
            "item",
            "steps",
            id,
            &crate::tables::RowState {
                values: values.as_object().unwrap(),
                withheld: &[],
                updated_at: at,
                version: Some(1),
            },
        )
        .unwrap();
    }

    fn filled(conn: &Connection, rows: &[(&str, i64, &str)]) {
        conn.execute("DELETE FROM table_rows", []).unwrap();
        for (id, count, at) in rows {
            row(conn, id, *count, at);
        }
    }

    fn receipt(conn: &Connection, id: &str, at: &str, removal: bool, seen: bool) {
        conn.execute(
            "INSERT INTO row_receipts (write_id, item_id, name, id, batch, at, removal, answered_at, seen)
             VALUES ('w-' || ?1, 'item', 'steps', ?1, 'b-' || ?1, ?2, ?3, ?4, ?5)",
            params![id, at, removal, store::now_millis(), seen],
        )
        .unwrap();
    }

    /// An answered put of `values`, with the fingerprint its answer gave.
    fn answered_put(conn: &Connection, id: &str, values: Value) {
        receipt(conn, id, TEN, false, true);
        conn.execute(
            "UPDATE row_receipts SET fingerprint = ?2 WHERE id = ?1",
            params![id, crate::fingerprints::of_row(values.as_object().unwrap())],
        )
        .unwrap();
    }

    fn bases_of(conn: &Connection) -> Vec<(String, i64, Option<String>)> {
        conn.prepare("SELECT id, version, fingerprint FROM row_bases ORDER BY id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    fn print(values: Value) -> Option<String> {
        Some(crate::fingerprints::of_row(values.as_object().unwrap()))
    }

    fn waiting(conn: &Connection, id: &str, seq: i64, follows: Option<&str>, row: &str) {
        conn.execute(
            "INSERT INTO queue (seq, id, kind, item_id, row_table, idempotency_key, payload, sent, queued_at, follows)
             VALUES (?1, ?2, 'write_rows', 'item', 'steps', ?2, '{\"operations\":[]}', 0, 'at', ?3)",
            params![seq, id, follows],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO rows_laid (write_id, seq, item_id, name, id, ops, at)
             VALUES (?1, ?2, 'item', 'steps', ?3, '[]', 'at')",
            params![id, seq, row],
        )
        .unwrap();
    }

    fn kept(conn: &Connection) -> Vec<(String, Option<String>, Option<String>, Value)> {
        conn.prepare(
            "SELECT verdict, reason, follows, payload FROM queue
              WHERE reason = 'server_restored' ORDER BY seq",
        )
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .unwrap()
        .map(|row| {
            let (verdict, reason, follows, payload) = row.unwrap();
            let payload: Value = serde_json::from_str(&payload).unwrap();
            (verdict, reason, follows, payload["operations"].clone())
        })
        .collect()
    }

    fn put(id: &str, count: i64) -> Value {
        json!({ "op": "put", "id": id, "values": { "count": count } })
    }

    const R: &str = "019a5b1e-7c41-7d2e-9f3a-5b8c2d4e6f70";

    fn noted(count: i64) -> Value {
        json!([{ "op": "put", "id": R, "values": { "count": count, "note": "later" } }])
    }

    fn patch_note() -> Value {
        json!([{ "op": "patch", "id": R, "values": { "note": "later" } }])
    }

    fn queued(conn: &Connection, id: &str, seq: i64, ops: Value, sent: bool) -> QueuedWrite {
        conn.execute(
            "INSERT INTO queue (seq, id, kind, item_id, row_table, idempotency_key, payload, sent, queued_at)
             VALUES (?1, ?2, 'write_rows', 'item', 'steps', ?2, ?3, ?4, 'at')",
            params![seq, id, json!({ "operations": ops }).to_string(), sent],
        )
        .unwrap();
        for op in ops.as_array().unwrap() {
            conn.execute(
                "INSERT INTO rows_laid (write_id, seq, item_id, name, id, ops, at)
                 VALUES (?1, ?2, 'item', 'steps', ?3, ?4, 'at')",
                params![id, seq, op["id"].as_str().unwrap(), json!([op]).to_string()],
            )
            .unwrap();
        }
        store::queued_write(conn, id).unwrap().unwrap()
    }

    fn server_row(conn: &Connection, id: &str, values: Value, at: &str) {
        crate::tables::hold_row(
            conn,
            "item",
            "steps",
            id,
            &crate::tables::RowState {
                values: values.as_object().unwrap(),
                withheld: &[],
                updated_at: at,
                version: Some(1),
            },
        )
        .unwrap();
    }

    fn rows_event(batch: &str, rows: Value) -> crate::wire::EventPayload {
        crate::wire::EventPayload {
            event_type: "rows.changed".into(),
            rows: Some(
                serde_json::from_value(json!({
                    "item": { "id": "item" },
                    "table": "steps",
                    "batch": batch,
                    "last_activity_at": LATER,
                    "rows": rows,
                }))
                .unwrap(),
            ),
            ..Default::default()
        }
    }

    #[test]
    fn a_table_owed_while_it_still_holds_its_rows_has_them_set_aside() {
        let conn = copy();
        row(&conn, R, 1, TEN);
        conn.execute("UPDATE item_tables SET state = 'owed'", [])
            .unwrap();
        hold_copy(&conn).unwrap();
        let held: i64 = conn
            .query_row("SELECT COUNT(*) FROM held_rows", [], |row| row.get(0))
            .unwrap();
        assert_eq!(held, 1);
    }

    #[test]
    fn a_write_the_server_took_while_its_table_waited_to_be_compared_is_laid_on_the_rows_set_aside()
    {
        let conn = copy();
        row(&conn, R, 1, TEN);
        hold_copy(&conn).unwrap();
        let write = queued(&conn, "w", 1, patch_note(), true);
        let made = print(json!({ "count": 1, "note": "later" }));
        let results = [json!({ "id": R, "outcome": "patched", "fingerprint": made })];
        keep_receipts(&conn, &write, "batch", LATER, &results, false).unwrap();
        fold(&conn, &write, Some(LATER), &results).unwrap();
        conn.execute_batch(
            "UPDATE queue SET verdict = 'accepted'; DELETE FROM rows_laid WHERE write_id = 'w';",
        )
        .unwrap();
        let held: String = conn
            .query_row("SELECT body FROM held_rows", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&held).unwrap(),
            noted(1)[0]["values"]
        );
        hold_copy(&conn).unwrap();

        conn.execute("DELETE FROM table_rows", []).unwrap();
        server_row(&conn, R, json!({ "count": 0 }), LATER);
        keep_lost(&conn, "item", "steps", &Log::default()).unwrap();
        assert_eq!(
            kept(&conn).first().map(|kept| kept.3.clone()),
            Some(patch_note()),
            "the patch the restored server lost was not kept"
        );
    }

    #[test]
    fn a_write_sent_and_unanswered_when_its_table_is_compared_is_laid_on_the_row_kept() {
        for (label, server, at) in [
            ("not yet taken", json!({ "count": 0 }), BEFORE),
            (
                "taken by the restored server",
                json!({ "count": 0, "note": "later" }),
                LATER,
            ),
        ] {
            let conn = copy();
            row(&conn, R, 1, TEN);
            answered_put(&conn, R, json!({ "count": 1 }));
            queued(&conn, "w", 1, patch_note(), true);
            hold_copy(&conn).unwrap();
            conn.execute("DELETE FROM table_rows", []).unwrap();
            server_row(&conn, R, server, at);
            keep_lost(&conn, "item", "steps", &Log::default()).unwrap();
            assert_eq!(
                kept(&conn).first().map(|kept| kept.3.clone()),
                Some(noted(1)),
                "{label}"
            );
        }
    }

    #[test]
    fn a_lost_write_is_kept_without_what_later_writes_replace_unless_a_delete_waits_with_them() {
        let patch = |values: Value| json!({ "op": "patch", "id": R, "values": values });
        let lost = patch(json!({ "count": 5, "note": "lost" }));
        let gone = json!({ "op": "delete", "id": R, "version": 1 });
        let put = json!({ "op": "put", "id": R, "values": { "count": 9 } });
        let note = patch_note()[0].clone();
        for (lost, outcome, waiting, left) in [
            (
                &lost,
                "patched",
                json!([note]),
                Some(patch(json!({ "count": 5 }))),
            ),
            (&lost, "patched", json!([gone, note]), Some(lost.clone())),
            (&lost, "patched", json!([put]), None),
            (&gone, "deleted", json!([put, note]), None),
        ] {
            let conn = copy();
            let first = queued(&conn, "w1", 1, json!([lost]), true);
            let results = [json!({ "id": R, "outcome": outcome })];
            keep_receipts(&conn, &first, "b", TEN, &results, false).unwrap();
            conn.execute_batch("UPDATE queue SET verdict = 'accepted'; DELETE FROM rows_laid;")
                .unwrap();
            for (at, op) in waiting.as_array().unwrap().iter().enumerate() {
                let seq = i64::try_from(at).unwrap() + 2;
                queued(&conn, &format!("w{seq}"), seq, json!([op]), true);
            }
            hold_copy(&conn).unwrap();
            server_row(&conn, R, json!({ "count": 0, "note": "later" }), LATER);
            keep_lost(&conn, "item", "steps", &Log::of(&[("b", Logged::Lost)])).unwrap();
            assert_eq!(
                kept(&conn).first().map(|kept| kept.3.clone()),
                left.map(|left| json!([left]))
            );
        }
    }

    #[test]
    fn writes_that_change_nothing_are_kept_as_one_and_only_over_an_earlier_answer() {
        let conn = copy();
        let answer = |id: &str, values: Value, outcome: &str, batch: &str| {
            let op = json!([{ "op": "patch", "id": R, "values": values }]);
            let write = queued(&conn, id, 1, op, true);
            let results = [json!({ "id": R, "outcome": outcome })];
            keep_receipts(&conn, &write, batch, TEN, &results, false).unwrap();
            conn.execute_batch("DELETE FROM queue; DELETE FROM rows_laid;")
                .unwrap();
            let kept = receipts(&conn, "item", "steps").unwrap();
            kept.into_iter()
                .map(|one| (one.batch, one.effect))
                .collect::<Vec<_>>()
        };
        let set = |values: Value| Effect::Patch(values.as_object().cloned().unwrap());
        assert_eq!(answer("w1", json!({ "count": 1 }), "unchanged", ""), []);
        answer("w2", json!({ "count": 5 }), "patched", "b");
        answer("w3", json!({ "count": 1 }), "unchanged", "");
        assert_eq!(
            answer("w4", json!({ "note": "x" }), "unchanged", ""),
            [
                ("b".to_string(), set(json!({ "count": 5 }))),
                (String::new(), set(json!({ "count": 1, "note": "x" }))),
            ]
        );
    }

    #[test]
    fn a_column_an_earlier_lost_write_set_is_kept_after_the_restored_server_answers_a_later_one() {
        let score = || json!([{ "op": "patch", "id": R, "values": { "score": 1 } }]);
        let note = || json!([{ "op": "patch", "id": R, "values": { "note": "x" } }]);
        for (label, folded) in [
            ("answered before the hold", false),
            ("answered while held", true),
        ] {
            let conn = copy();
            server_row(&conn, R, json!({ "name": "Ada", "score": 1 }), TEN);
            let first = queued(&conn, "w1", 1, score(), true);
            let results = [json!({ "id": R, "outcome": "patched",
                "fingerprint": print(json!({ "name": "Ada", "score": 1 })) })];
            keep_receipts(&conn, &first, "b1", TEN, &results, true).unwrap();
            conn.execute_batch("UPDATE queue SET verdict = 'accepted'; DELETE FROM rows_laid;")
                .unwrap();
            let second = queued(&conn, "w2", 2, note(), true);
            // The restored server took the second write onto the backup's row, which lacks `score`.
            let results = [json!({ "id": R, "outcome": "patched",
                "fingerprint": print(json!({ "name": "Ada", "note": "x" })) })];
            if folded {
                hold_copy(&conn).unwrap();
                keep_receipts(&conn, &second, "b2", LATER, &results, false).unwrap();
                fold(&conn, &second, Some(LATER), &results).unwrap();
            } else {
                keep_receipts(&conn, &second, "b2", LATER, &results, true).unwrap();
                row_writes::taken(
                    &conn,
                    "item",
                    "steps",
                    Some("b2"),
                    &[row_writes::Taken {
                        write: &second,
                        results: &results,
                    }],
                )
                .unwrap();
                hold_copy(&conn).unwrap();
            }
            conn.execute_batch("UPDATE queue SET verdict = 'accepted'; DELETE FROM rows_laid;")
                .unwrap();
            conn.execute("DELETE FROM table_rows", []).unwrap();
            server_row(&conn, R, json!({ "name": "Ada", "note": "x" }), LATER);
            keep_lost(&conn, "item", "steps", &Log::default()).unwrap();
            assert_eq!(
                kept(&conn).first().map(|kept| kept.3.clone()),
                Some(json!([{ "op": "patch", "id": R, "values": { "note": "x", "score": 1 } }])),
                "{label}"
            );

            // The witness: a server row holding both columns shows the outcome.
            let conn = copy();
            server_row(&conn, R, json!({ "name": "Ada" }), TEN);
            let first = queued(&conn, "w1", 1, score(), true);
            let results = [json!({ "id": R, "outcome": "patched",
                "fingerprint": print(json!({ "name": "Ada", "score": 1 })) })];
            keep_receipts(&conn, &first, "b1", TEN, &results, true).unwrap();
            let second = queued(&conn, "w2", 2, note(), true);
            let results = [json!({ "id": R, "outcome": "patched",
                "fingerprint": print(json!({ "name": "Ada", "score": 1, "note": "x" })) })];
            keep_receipts(&conn, &second, "b2", LATER, &results, true).unwrap();
            conn.execute_batch("UPDATE queue SET verdict = 'accepted'; DELETE FROM rows_laid;")
                .unwrap();
            hold_copy(&conn).unwrap();
            conn.execute("DELETE FROM table_rows", []).unwrap();
            server_row(
                &conn,
                R,
                json!({ "name": "Ada", "score": 1.0, "note": "x" }),
                LATER,
            );
            keep_lost(&conn, "item", "steps", &Log::default()).unwrap();
            assert!(kept(&conn).is_empty(), "{label}");
        }
    }

    #[test]
    fn a_row_is_compared_by_fingerprint_whatever_spelling_its_numbers_take() {
        for (label, server, expected) in [
            ("the same value", json!({ "count": 1, "extra": 1 }), 0),
            ("another value", json!({ "count": 1, "extra": 2 }), 1),
        ] {
            let conn = copy();
            server_row(&conn, R, json!({ "count": 1.0, "extra": 1.0 }), TEN);
            answered_put(&conn, R, json!({ "count": 1.0, "extra": 1.0 }));
            hold_copy(&conn).unwrap();
            conn.execute("DELETE FROM table_rows", []).unwrap();
            server_row(&conn, R, server, LATER);
            keep_lost(&conn, "item", "steps", &Log::default()).unwrap();
            assert_eq!(kept(&conn).len(), expected, "{label}");
        }
    }

    #[test]
    fn rows_unseen_receipts_name_are_set_aside_before_an_expiry_clears_the_copy() {
        let conn = copy();
        row(&conn, "a", 1, TEN);
        receipt(&conn, "a", TEN, false, false);
        crate::reach::expire(&conn).unwrap();
        hold_unseen(&conn, None).unwrap();
        filled(&conn, &[("a", 0, BEFORE)]);
        keep_lost(&conn, "item", "steps", &Log::default()).unwrap();
        assert_eq!(
            kept(&conn).first().map(|kept| kept.3.clone()),
            Some(json!([put("a", 1)]))
        );
    }

    #[test]
    fn a_check_under_another_reach_keeps_only_the_tables_of_items_the_new_key_reads() {
        // The witness: a key that still reads the note keeps its lost row, blocked `server_restored`.
        for (unread, held) in [(&[][..], 1), (&["core.note"][..], 0)] {
            let conn = copy();
            row(&conn, "a", 1, TEN);
            receipt(&conn, "a", TEN, false, false);
            crate::reach::expire(&conn).unwrap();
            let reach = crate::reach::Readable::without(unread, &[]);
            hold_unseen(&conn, Some(&reach)).unwrap();
            let tables: i64 = conn
                .query_row("SELECT count(*) FROM held_tables", [], |row| row.get(0))
                .unwrap();
            assert_eq!(tables, held, "{unread:?}");
            if held == 0 {
                continue;
            }
            filled(&conn, &[("a", 0, BEFORE)]);
            keep_lost(&conn, "item", "steps", &Log::default()).unwrap();
            let reasons: Vec<Option<String>> = conn
                .prepare("SELECT reason FROM queue WHERE kind = 'write_rows'")
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            assert_eq!(reasons, [Some("server_restored".to_string())]);
        }
    }

    #[test]
    fn a_row_the_log_showed_after_an_expiry_is_let_go_and_one_it_did_not_stays() {
        let conn = copy();
        row(&conn, "a", 1, TEN);
        row(&conn, "b", 1, TEN);
        receipt(&conn, "a", TEN, false, false);
        receipt(&conn, "b", TEN, false, false);
        crate::reach::expire(&conn).unwrap();
        conn.execute("UPDATE row_receipts SET seen = 1 WHERE id = 'a'", [])
            .unwrap();
        let_go_seen(&conn).unwrap();
        let held: Vec<String> = conn
            .prepare("SELECT id FROM held_rows ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(held, ["b"]);
        conn.execute("UPDATE row_receipts SET seen = 1", [])
            .unwrap();
        let_go_seen(&conn).unwrap();
        let tables: i64 = conn
            .query_row("SELECT count(*) FROM held_tables", [], |row| row.get(0))
            .unwrap();
        assert_eq!(tables, 0);
    }

    #[test]
    fn an_answer_kept_with_no_fingerprint_is_judged_by_its_time_alone() {
        let mine = json!({ "count": 2, "note": "mine" });
        let theirs = json!({ "count": 2, "note": "theirs" });
        for how in ["an expiry", "a check before a hydration", "a found restore"] {
            for (at, expected) in [(LATER, Vec::new()), (BEFORE, vec![mine.clone()])] {
                let conn = copy();
                server_row(&conn, "a", mine.clone(), LATER);
                receipt(&conn, "a", LATER, false, false);
                match how {
                    "an expiry" => crate::reach::expire(&conn).unwrap(),
                    "a check before a hydration" => hold_unseen(&conn, None).unwrap(),
                    _ => hold_copy(&conn).unwrap(),
                }
                conn.execute("DELETE FROM table_rows", []).unwrap();
                server_row(&conn, "a", theirs.clone(), at);
                keep_lost(&conn, "item", "steps", &Log::default()).unwrap();
                let values: Vec<Value> = kept(&conn)
                    .into_iter()
                    .map(|kept| kept.3[0]["values"].clone())
                    .collect();
                assert_eq!(values, expected, "{how}, the server's row at {at}");
            }
        }
    }

    #[test]
    fn a_row_write_stays_held_while_a_hydration_has_cleared_its_item_until_it_is_trashed() {
        let conn = copy();
        waiting(&conn, "w", 1, None, "a");
        let holds = |conn: &Connection| {
            let write = store::queued_write(conn, "w").unwrap().unwrap();
            holds_back(conn, &write).unwrap()
        };
        mark(&conn, "item", "steps", false).unwrap();
        conn.execute_batch("DELETE FROM item_tables; DELETE FROM items;")
            .unwrap();
        assert!(holds(&conn), "the copy holds no item");
        store::upsert_item(
            &conn,
            &store::testing::note("item", "T", "", BEFORE),
            None,
            &marfa_rules::catalog::Indexing::default(),
        )
        .unwrap();
        assert!(holds(&conn), "the item came back");
        conn.execute("UPDATE items SET state = 'trashed'", [])
            .unwrap();
        assert!(!holds(&conn), "an item in the bin has no rows to compare");
    }

    #[test]
    fn a_marked_table_is_let_go_only_whole_with_no_restore_found_and_every_write_shown() {
        for (state, restored, shown, left) in [
            ("whole", false, true, false),
            ("whole", false, false, true),
            ("whole", true, true, true),
            ("filling", false, true, true),
            ("owed", false, true, true),
        ] {
            let conn = copy();
            row(&conn, "a", 1, TEN);
            row(&conn, "b", 1, TEN);
            receipt(&conn, "a", TEN, false, false);
            hold_unseen(&conn, None).unwrap();
            mark(&conn, "item", "steps", restored).unwrap();
            // A second write to the table that waits for its own event.
            receipt(&conn, "b", TEN, false, shown);
            conn.execute("UPDATE row_receipts SET seen = 1 WHERE id = 'a'", [])
                .unwrap();
            conn.execute("UPDATE item_tables SET state = ?1", [state])
                .unwrap();
            let_go_shown(&conn, None).unwrap();
            for from in ["held_tables", "held_rows"] {
                assert_eq!(
                    store::count(&conn, from).unwrap(),
                    u64::from(left),
                    "{from}, {state}, a restore found: {restored}, all shown: {shown}"
                );
            }
        }
    }

    #[test]
    fn a_table_left_marked_is_not_compared_after_an_expiry_or_a_hydration_that_finds_no_restore() {
        type Clears = fn(&Connection) -> Result<()>;
        let expiry: Clears = crate::reach::expire;
        let hydration: Clears = |conn| store::restored::hold_unseen(conn, None);
        for (how, clears) in [("an expiry", expiry), ("a hydration", hydration)] {
            // The witness: the table of a write no event has shown is compared.
            for (shown, compared) in [(true, 0), (false, 1)] {
                let conn = copy();
                row(&conn, "a", 1, TEN);
                receipt(&conn, "a", TEN, false, shown);
                mark(&conn, "item", "steps", false).unwrap();
                clears(&conn).unwrap();
                assert_eq!(
                    store::count(&conn, "held_tables").unwrap(),
                    compared,
                    "{how}, shown: {shown}"
                );
            }
        }
    }

    /// The row as the rows set aside for a comparison hold it.
    fn set_aside(conn: &Connection) -> Option<Value> {
        conn.query_row("SELECT body FROM held_rows WHERE id = ?1", [R], |row| {
            row.get::<_, String>(0)
        })
        .optional()
        .unwrap()
        .map(|body| serde_json::from_str(&body).unwrap())
    }

    /// A put of the row, answered in `batch` and shown or not, whose row a read then replaced with another writer's.
    fn replaced(batch: &str, shown: bool) -> Connection {
        let conn = copy();
        let mine = json!({ "count": 1, "note": "mine" });
        let ops = json!([{ "op": "put", "id": R, "values": mine }]);
        let write = queued(&conn, "put", 1, ops, true);
        server_row(&conn, R, mine, TEN);
        let created = [json!({ "id": R, "outcome": "created" })];
        keep_receipts(&conn, &write, batch, TEN, &created, shown).unwrap();
        conn.execute("DELETE FROM queue", []).unwrap();
        hold_replaced(&conn, "item", "steps", &[R.to_string()]).unwrap();
        server_row(&conn, R, json!({ "count": 1, "note": "theirs" }), LATER);
        conn
    }

    #[test]
    fn a_row_a_read_replaced_is_compared_as_an_unshown_write_left_it_and_as_the_copy_holds_it_once_shown()
     {
        let theirs = json!({ "id": R, "values": { "note": "again" } });
        let deleted = json!({ "id": R, "deleted": true });
        for (shown, event, expected) in [
            (false, None, "mine"),
            (false, Some(("another", theirs)), "mine"),
            (false, Some(("another", deleted)), "mine"),
            (false, Some(("own", json!({ "id": R }))), "theirs"),
            (true, None, "theirs"),
        ] {
            for restored in [false, true] {
                let conn = replaced("own", shown);
                assert_eq!(set_aside(&conn).is_some(), !shown);
                assert_eq!(marked(&conn, "item", "steps").unwrap(), None);
                if let Some((batch, row)) = &event {
                    let event = rows_event(batch, json!([row]));
                    seen_by(&conn, event.rows.as_ref().unwrap()).unwrap();
                    assert_eq!(set_aside(&conn).is_some(), *batch != "own", "{row}");
                }
                if restored {
                    hold_copy(&conn).unwrap();
                } else {
                    // A write no event has shown, so that the row is compared.
                    let ops = json!([{ "op": "patch", "id": R, "values": { "count": 1 } }]);
                    let write = queued(&conn, "patch", 2, ops, true);
                    let patched = [json!({ "id": R, "outcome": "patched" })];
                    keep_receipts(&conn, &write, "later", LATER, &patched, false).unwrap();
                    hold_named(&conn, None).unwrap();
                }
                assert_eq!(
                    set_aside(&conn).unwrap()["note"],
                    expected,
                    "shown {shown}, then {event:?}, a restore found: {restored}"
                );
            }
        }
    }

    #[test]
    fn a_check_that_shows_the_write_or_a_hydration_that_ends_lets_go_of_the_row_a_read_replaced() {
        use crate::scripted::{Scripted, certified, json as answer};
        let mine = json!({ "count": 1, "note": "mine" });
        let theirs = json!({ "count": 1, "note": "theirs" });
        for (held, left) in [(&mine, false), (&theirs, true)] {
            let server = Scripted::start();
            let core = crate::stop_tests::copy(&server);
            {
                let conn = core.conn().unwrap();
                conn.execute(
                    "INSERT INTO row_receipts
                       (write_id, item_id, name, id, batch, at, removal, answered_at, seen, fingerprint)
                     VALUES ('put', 'item', 'steps', ?1, 'own', ?2, 0, 1, 0, ?3)",
                    params![R, TEN, print(mine.clone())],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO held_rows (item_id, name, id, body, updated_at)
                     VALUES ('item', 'steps', ?1, ?2, ?3)",
                    params![R, mine.to_string(), TEN],
                )
                .unwrap();
            }
            let row = json!({
                "id": R, "values": held, "updated_at": LATER, "version": 2,
                "fingerprint": print(held.clone()),
            });
            let page = json!({ "data": [row], "next_cursor": null });
            server.on(
                "/items/item/tables/steps/rows",
                vec![certified(answer(200, &page.to_string()))],
            );
            let http = core.http().unwrap();
            let stop = AtomicBool::new(false);
            assert_eq!(lost(&core, http, &stop, i64::MAX, true).unwrap(), left);
            let conn = core.conn().unwrap();
            assert_eq!(set_aside(&conn).is_some(), left);
            passed(&conn).unwrap();
            assert_eq!(set_aside(&conn), None);
        }
    }

    #[test]
    fn an_answer_changes_the_replaced_row_it_names_and_sets_aside_no_other() {
        let conn = replaced("own", false);
        let other = "019a5b1e-7c41-7d2e-9f3a-5b8c2d4e6f7b";
        let ops = json!([
            { "op": "patch", "id": R, "values": { "count": 30 } },
            { "op": "put", "id": other, "values": { "count": 2 } },
        ]);
        let write = queued(&conn, "patch", 2, ops, true);
        let results = [
            json!({ "id": R, "outcome": "patched" }),
            json!({ "id": other, "outcome": "created" }),
        ];
        fold(&conn, &write, Some(LATER), &results).unwrap();
        assert_eq!(
            set_aside(&conn),
            Some(json!({ "count": 30, "note": "mine" }))
        );
        assert_eq!(store::count(&conn, "held_rows").unwrap(), 1);
    }

    #[test]
    fn a_write_before_a_removal_goes_back_once_the_removal_is_undone() {
        let conn = copy();
        let one = |id: &str, seq, op: Value, batch: &str, outcome: &str| {
            let write = queued(&conn, id, seq, json!([op]), true);
            let results = [json!({ "id": R, "outcome": outcome })];
            keep_receipts(&conn, &write, batch, TEN, &results, false).unwrap();
        };
        one("made", 1, put(R, 1), "first", "replaced");
        one(
            "removed",
            2,
            json!({ "op": "delete", "id": R }),
            "both",
            "deleted",
        );
        one("again", 3, put(R, 3), "both", "created");
        let undo = QueuedWrite {
            kind: WriteKind::UndoRows,
            id: "undo".into(),
            body: json!({ "batch": "both" }),
            ..queued(&conn, "undo", 4, json!([]), true)
        };
        let back = [json!({ "id": R, "outcome": "replaced", "values": { "count": 1 } })];
        keep_receipts(&conn, &undo, "undone", LATER, &back, false).unwrap();
        let lost = lost_of(&receipts(&conn, "item", "steps").unwrap(), |_| Logged::Lost);
        let row = json!({ "count": 1 }).as_object().cloned();
        assert_eq!(lost.unwrap().effect, Effect::Put(row));
    }

    #[test]
    fn an_event_that_comes_before_its_answer_is_seen_whatever_the_copy_holds_of_its_table() {
        for state in ["online", "owed", "filling", "whole", "not held"] {
            let conn = copy();
            match state {
                "not held" => conn.execute("DELETE FROM item_tables", []).unwrap(),
                _ => conn
                    .execute("UPDATE item_tables SET state = ?1", [state])
                    .unwrap(),
            };
            let write = queued(&conn, "w", 1, json!([put(R, 1)]), true);
            let event = rows_event("early", json!([{ "id": R, "values": { "count": 1 } }]));
            store::restored::receipts_seen(&conn, "rows.changed", &event).unwrap();
            let seen = batch_seen(&conn, "early").unwrap();
            let created = [json!({ "id": R, "outcome": "created" })];
            keep_receipts(&conn, &write, "early", LATER, &created, seen).unwrap();
            let left: Vec<bool> = conn
                .prepare("SELECT seen FROM row_receipts")
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            assert_eq!(left, vec![true], "{state}");
        }

        // The witness: with no row write waiting on its answer, an event is another writer's, and nothing is taken as seen.
        let conn = copy();
        conn.execute("UPDATE item_tables SET state = 'online'", [])
            .unwrap();
        let event = rows_event("theirs", json!([{ "id": "a", "values": { "count": 1 } }]));
        store::restored::receipts_seen(&conn, "rows.changed", &event).unwrap();
        assert!(!batch_seen(&conn, "theirs").unwrap());
    }

    fn undo(conn: &Connection, id: &str, seq: i64) -> QueuedWrite {
        conn.execute(
            "INSERT INTO queue (seq, id, kind, item_id, row_table, idempotency_key, payload, sent, queued_at)
             VALUES (?1, ?2, 'undo_rows', 'item', 'steps', ?2, '{\"batch\":\"b\"}', 1, 'at')",
            params![seq, id],
        )
        .unwrap();
        store::queued_write(conn, id).unwrap().unwrap()
    }

    #[test]
    fn the_final_outcome_of_a_rows_writes_is_kept_an_undo_counted() {
        let (a, b, e, f) = (
            "019a5b1e-7c41-7d2e-9f3a-5b8c2d4e6f7a",
            "019a5b1e-7c41-7d2e-9f3a-5b8c2d4e6f7b",
            "019a5b1e-7c41-7d2e-9f3a-5b8c2d4e6f7e",
            "019a5b1e-7c41-7d2e-9f3a-5b8c2d4e6f7f",
        );
        for undone in [true, false] {
            let conn = copy();
            let mut seq = 0;
            let answer = |conn: &Connection, write: QueuedWrite, results: Value| {
                let results = results.as_array().unwrap().clone();
                keep_receipts(conn, &write, &write.id, LATER, &results, true).unwrap();
            };
            let mut write = |conn: &Connection, ops: Value| {
                seq += 1;
                queued(conn, &format!("w{seq}"), seq, ops, true)
            };
            let w = write(
                &conn,
                json!([
                    { "op": "patch", "id": a, "values": { "note": "one" } },
                    { "op": "patch", "id": b, "values": { "note": "gone" } },
                ]),
            );
            answer(
                &conn,
                w,
                json!([
                    { "id": a, "outcome": "patched", "fingerprint": print(json!({ "count": 1, "note": "one" })) },
                    { "id": b, "outcome": "patched", "fingerprint": print(json!({ "count": 2, "note": "gone" })) },
                ]),
            );
            let w = write(&conn, json!([put(a, 10)]));
            answer(
                &conn,
                w,
                json!([{ "id": a, "outcome": "replaced", "fingerprint": print(json!({ "count": 10 })) }]),
            );
            let w = write(
                &conn,
                json!([
                    { "op": "patch", "id": a, "values": { "note": "two" } },
                    { "op": "delete", "id": b },
                ]),
            );
            answer(
                &conn,
                w,
                json!([
                    { "id": a, "outcome": "patched", "fingerprint": print(json!({ "count": 10, "note": "two" })) },
                    { "id": b, "outcome": "deleted" },
                ]),
            );
            let w = write(
                &conn,
                json!([{ "op": "patch", "id": e, "values": { "count": 30 } }]),
            );
            answer(
                &conn,
                w,
                json!([{ "id": e, "outcome": "patched", "fingerprint": print(json!({ "count": 30 })) }]),
            );
            let w = write(&conn, json!([put(f, 6)]));
            answer(
                &conn,
                w,
                json!([{ "id": f, "outcome": "created", "fingerprint": print(json!({ "count": 6 })) }]),
            );
            if undone {
                answer(
                    &conn,
                    undo(&conn, "u1", 90),
                    json!([
                        { "id": e, "outcome": "replaced", "version": 9, "fingerprint": print(json!({ "count": 3 })), "values": { "count": 3 } },
                    ]),
                );
                answer(
                    &conn,
                    undo(&conn, "u2", 91),
                    json!([
                        { "id": f, "outcome": "deleted", "version": null, "fingerprint": null, "values": null },
                    ]),
                );
            }
            conn.execute("DELETE FROM rows_laid", []).unwrap();
            filled(&conn, &[]);
            server_row(&conn, a, json!({ "count": 10, "note": "two" }), LATER);
            if undone {
                server_row(&conn, e, json!({ "count": 3 }), LATER);
            } else {
                server_row(&conn, e, json!({ "count": 30 }), LATER);
                server_row(&conn, f, json!({ "count": 6 }), LATER);
            }
            hold_copy(&conn).unwrap();

            filled(&conn, &[]);
            server_row(&conn, a, json!({ "count": 1 }), BEFORE);
            server_row(&conn, b, json!({ "count": 2 }), BEFORE);
            server_row(&conn, e, json!({ "count": 3 }), BEFORE);
            keep_lost(&conn, "item", "steps", &Log::default()).unwrap();
            let mut expected = vec![
                json!({ "op": "put", "id": a, "values": { "count": 10, "note": "two" } }),
                json!({ "op": "delete", "id": b }),
            ];
            if !undone {
                // The witness: the writes an undo reversed are kept where nothing counts it.
                expected.push(json!({ "op": "patch", "id": e, "values": { "count": 30 } }));
                expected.push(put(f, 6));
            }
            assert_eq!(
                kept(&conn).first().map(|kept| kept.3.clone()),
                Some(Value::Array(expected)),
                "undone {undone}"
            );
        }
    }

    #[test]
    fn a_row_another_writer_removes_after_the_rows_were_set_aside_is_not_kept() {
        let conn = copy();
        row(&conn, "a", 1, TEN);
        row(&conn, "b", 2, TEN);
        hold_copy(&conn).unwrap();
        conn.execute("UPDATE item_tables SET state = 'owed'", [])
            .unwrap();
        let event = rows_event("theirs", json!([{ "id": "a", "deleted": true }]));
        store::restored::receipts_seen(&conn, "rows.changed", &event).unwrap();
        filled(&conn, &[]);
        keep_lost(&conn, "item", "steps", &Log::default()).unwrap();
        assert_eq!(
            kept(&conn).first().map(|kept| kept.3.clone()),
            Some(json!([put("b", 2)]))
        );
    }

    #[test]
    fn a_write_taken_while_its_table_fills_is_kept_as_the_patch_it_made() {
        let conn = copy();
        conn.execute("UPDATE item_tables SET state = 'filling'", [])
            .unwrap();
        row(&conn, R, 1, TEN);
        let write = queued(&conn, "w", 1, patch_note(), true);
        let made = print(json!({ "count": 1, "note": "later" }));
        let results = [json!({ "id": R, "outcome": "patched", "fingerprint": made })];
        row_writes::taken(
            &conn,
            "item",
            "steps",
            Some("batch"),
            &[row_writes::Taken {
                write: &write,
                results: &results,
            }],
        )
        .unwrap();
        keep_receipts(&conn, &write, "batch", LATER, &results, false).unwrap();
        conn.execute("UPDATE queue SET verdict = 'accepted'", [])
            .unwrap();
        hold_copy(&conn).unwrap();
        conn.execute("DELETE FROM table_rows", []).unwrap();
        server_row(&conn, R, json!({ "count": 0 }), BEFORE);
        keep_lost(&conn, "item", "steps", &Log::default()).unwrap();
        assert_eq!(
            kept(&conn).first().map(|kept| kept.3.clone()),
            Some(patch_note())
        );
    }

    #[test]
    fn a_read_that_says_nothing_lets_go_only_of_the_receipts_answered_before_it() {
        use crate::scripted::{Scripted, refusal};
        let server = Scripted::start();
        let core = crate::stop_tests::copy(&server);
        let now = store::now_millis();
        {
            let conn = core.conn().unwrap();
            store::upsert_item(
                &conn,
                &store::testing::note("item", "T", "", BEFORE),
                None,
                &marfa_rules::catalog::Indexing::default(),
            )
            .unwrap();
            conn.execute(
                "INSERT INTO item_tables (item_id, name, state) VALUES ('item', 'steps', 'whole')",
                [],
            )
            .unwrap();
            for (id, answered) in [("early", now - 1_000), ("late", now + 1_000)] {
                conn.execute(
                    "INSERT INTO row_receipts (write_id, item_id, name, id, batch, at, removal, answered_at)
                     VALUES (?1, 'item', 'steps', ?1, ?1, ?2, 0, ?3)",
                    params![id, TEN, answered],
                )
                .unwrap();
            }
        }
        server.on(
            "/items/item/tables/steps/rows",
            vec![refusal(400, "validation_failed")],
        );
        let stop = AtomicBool::new(false);
        assert!(!lost(&core, core.http().unwrap(), &stop, now, true).unwrap());
        let left: Vec<String> = core
            .conn()
            .unwrap()
            .prepare("SELECT id FROM row_receipts")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(left, vec!["late".to_string()]);
    }

    #[test]
    fn a_row_write_to_a_table_waiting_to_be_compared_is_held_back_until_it_is() {
        use crate::scripted::{Scripted, certified, json as answer};
        let path = "/items/item/tables/steps/rows";
        for marked in [false, true] {
            let server = Scripted::start();
            let core = crate::stop_tests::copy(&server);
            {
                let conn = core.conn().unwrap();
                store::upsert_item(
                    &conn,
                    &store::testing::note("item", "T", "", BEFORE),
                    None,
                    &marfa_rules::catalog::Indexing::default(),
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO item_tables (item_id, name, state) VALUES ('item', 'steps', 'owed')",
                    [],
                )
                .unwrap();
                if marked {
                    mark(&conn, "item", "steps", false).unwrap();
                }
                queued(&conn, "w", 1, json!([put(R, 1)]), false);
            }
            server.on(
                path,
                vec![certified(answer(
                    200,
                    &json!({
                        "batch": "019a5b1e-9c33-7e5f-8a6b-7c8d9e0f1a2b",
                        "last_activity_at": LATER,
                        "results": [{ "id": R, "outcome": "created" }],
                    })
                    .to_string(),
                ))],
            );
            let report = core.drain().unwrap();
            assert_eq!(
                server.seen(path).len(),
                usize::from(!marked),
                "marked {marked}: {report:?}"
            );
            let write = store::queued_write(&core.conn().unwrap(), "w")
                .unwrap()
                .unwrap();
            if marked {
                assert_eq!(
                    (write.verdict, write.reason.as_deref()),
                    (
                        Some(crate::model::Verdict::Blocked),
                        Some(crate::model::AWAITING_DEPENDENCY)
                    )
                );
            }
        }
    }

    #[test]
    fn a_receipt_is_kept_for_each_row_changed_or_removed_and_seen_once_its_own_event_shows_it() {
        let conn = copy();
        waiting(&conn, "write", 1, None, "a");
        let write = store::queued_write(&conn, "write").unwrap().unwrap();
        let results = [
            json!({ "id": "a", "outcome": "created" }),
            json!({ "id": "b", "outcome": "deleted" }),
            json!({ "id": "c", "outcome": "unchanged" }),
            json!({ "id": "d", "outcome": "absent" }),
        ];
        keep_receipts(&conn, &write, "batch", TEN, &results, false).unwrap();
        let receipts = |conn: &Connection| -> Vec<(String, bool, bool)> {
            conn.prepare("SELECT id, removal, seen FROM row_receipts ORDER BY id")
                .unwrap()
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        assert_eq!(
            receipts(&conn),
            vec![("a".into(), false, false), ("b".into(), true, false)]
        );
        let event: RowsEvent = serde_json::from_value(json!({
            "item": { "id": "item" },
            "table": "steps",
            "batch": "batch",
            "last_activity_at": TEN,
            "rows": [],
        }))
        .unwrap();
        seen_by(&conn, &event).unwrap();
        assert_eq!(
            receipts(&conn),
            vec![("a".into(), false, true), ("b".into(), true, true)]
        );

        keep_receipts(
            &conn,
            &write,
            "again",
            LATER,
            &[json!({ "id": "b", "outcome": "created" })],
            false,
        )
        .unwrap();
        assert_eq!(
            receipts(&conn),
            vec![("a".into(), false, true), ("b".into(), false, false)]
        );

        conn.execute("DELETE FROM row_receipts", []).unwrap();
        keep_receipts(&conn, &write, "late", LATER, &results, true).unwrap();
        assert_eq!(
            receipts(&conn),
            vec![("a".into(), false, true), ("b".into(), true, true)]
        );
    }

    #[test]
    fn a_row_this_device_wrote_twice_is_judged_lost_by_its_last_answer_alone() {
        use crate::scripted::{Scripted, certified, json as answer};
        let (first, last) = (json!({ "count": 1 }), json!({ "count": 2 }));
        for (held, expected) in [(last.clone(), false), (first.clone(), true)] {
            let server = Scripted::start();
            let core = crate::stop_tests::copy(&server);
            {
                let conn = core.conn().unwrap();
                store::upsert_item(
                    &conn,
                    &store::testing::note("item", "T", "", BEFORE),
                    None,
                    &marfa_rules::catalog::Indexing::default(),
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO item_tables (item_id, name, state) VALUES ('item', 'steps', 'whole')",
                    [],
                )
                .unwrap();
                for (seq, values) in [(1, &first), (2, &last)] {
                    let write = queued(&conn, &format!("w{seq}"), seq, json!([put(R, seq)]), true);
                    let results = [
                        json!({ "id": R, "outcome": "replaced", "fingerprint": print(values.clone()) }),
                    ];
                    keep_receipts(&conn, &write, &format!("b{seq}"), TEN, &results, false).unwrap();
                }
            }
            let page = json!({ "data": [{
                "id": R, "values": held, "updated_at": LATER, "version": 7,
                "fingerprint": print(held.clone()),
            }] });
            server.on(
                "/items/item/tables/steps/rows",
                vec![certified(answer(200, &page.to_string()))],
            );
            let stop = AtomicBool::new(false);
            assert_eq!(
                lost(&core, core.http().unwrap(), &stop, i64::MAX, true).unwrap(),
                expected,
                "the server holds {held}"
            );
        }
    }

    #[test]
    fn a_read_of_the_rows_that_says_nothing_sets_their_receipts_aside() {
        use crate::scripted::{Scripted, certified, json as answer, refusal};
        let cases = [
            (
                "a page of no rows",
                certified(answer(200, r#"{"data":[]}"#)),
                true,
            ),
            (
                "a page that is no rows",
                certified(answer(200, r#"{"rows":"none"}"#)),
                false,
            ),
            (
                "400 validation_failed",
                refusal(400, "validation_failed"),
                false,
            ),
        ];
        for (name, read, expected) in cases {
            let server = Scripted::start();
            let core = crate::stop_tests::copy(&server);
            {
                let conn = core.conn().unwrap();
                store::upsert_item(
                    &conn,
                    &store::testing::note("item", "T", "", BEFORE),
                    None,
                    &marfa_rules::catalog::Indexing::default(),
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO item_tables (item_id, name, state) VALUES ('item', 'steps', 'whole')",
                    [],
                )
                .unwrap();
                receipt(&conn, "a", TEN, false, false);
            }
            let path = "/items/item/tables/steps/rows";
            server.on(path, vec![read]);
            let stop = AtomicBool::new(false);
            let http = core.http().unwrap();
            assert_eq!(
                lost(&core, http, &stop, i64::MAX, true).unwrap(),
                expected,
                "{name}"
            );
            assert_eq!(server.seen(path).len(), 1, "{name}");
            if !expected {
                assert!(!lost(&core, http, &stop, i64::MAX, true).unwrap(), "{name}");
                assert_eq!(server.seen(path).len(), 1, "{name} was read again");
            }
        }
    }

    #[test]
    fn a_table_filled_again_keeps_each_row_the_server_lost_and_nothing_it_holds() {
        let conn = copy();
        for (id, count) in [("same", 1), ("behind", 2), ("gone", 3), ("theirs", 4)] {
            row(&conn, id, count, TEN);
        }
        answered_put(&conn, "same", json!({ "count": 1 }));
        answered_put(&conn, "behind", json!({ "count": 2 }));
        receipt(&conn, "removed", TEN, true, true);
        receipt(&conn, "removed-too", TEN, true, true);
        hold_copy(&conn).unwrap();

        filled(
            &conn,
            &[
                ("same", 1, TEN),
                ("behind", 0, BEFORE),
                ("theirs", 5, LATER),
                ("removed", 6, BEFORE),
            ],
        );
        keep_lost(&conn, "item", "steps", &Log::default()).unwrap();
        assert_eq!(
            kept(&conn),
            vec![(
                "blocked".into(),
                Some("server_restored".into()),
                None,
                json!([
                    put("behind", 2),
                    put("gone", 3),
                    { "op": "delete", "id": "removed" },
                ])
            )]
        );
        assert_eq!(
            bases_of(&conn),
            vec![
                ("behind".into(), 1, print(json!({ "count": 0 }))),
                ("gone".into(), 0, None),
                ("removed".into(), 1, print(json!({ "count": 6 }))),
            ]
        );
        let left: i64 = conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM held_rows) + (SELECT COUNT(*) FROM held_tables)",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn a_row_of_a_read_only_item_this_device_never_wrote_is_not_kept() {
        let conn = copy();
        conn.execute("UPDATE items SET read_only = 1", []).unwrap();
        row(&conn, "theirs", 3, TEN);
        row(&conn, "gone", 3, TEN);
        answered_put(&conn, "gone", json!({ "count": 3 }));
        hold_copy(&conn).unwrap();
        filled(&conn, &[]);
        keep_lost(&conn, "item", "steps", &Log::default()).unwrap();
        assert_eq!(kept(&conn)[0].3, json!([put("gone", 3)]));

        let conn = copy();
        conn.execute("UPDATE items SET read_only = 1", []).unwrap();
        row(&conn, "theirs", 3, TEN);
        hold_copy(&conn).unwrap();
        filled(&conn, &[]);
        keep_lost(&conn, "item", "steps", &Log::default()).unwrap();
        assert!(kept(&conn).is_empty());
    }

    #[test]
    fn a_row_this_device_wrote_to_a_table_of_a_read_only_item_is_kept() {
        let conn = copy();
        conn.execute("UPDATE items SET read_only = 1", []).unwrap();
        row(&conn, "gone", 3, TEN);
        answered_put(&conn, "gone", json!({ "count": 3 }));
        hold_copy(&conn).unwrap();
        filled(&conn, &[]);
        keep_lost(&conn, "item", "steps", &Log::default()).unwrap();
        assert_eq!(
            kept(&conn),
            vec![(
                "blocked".into(),
                Some("server_restored".into()),
                None,
                json!([put("gone", 3)])
            )]
        );
    }

    #[test]
    fn rows_set_aside_outlast_an_interrupted_fill_and_a_second_hold_and_are_kept_once_whole() {
        let conn = copy();
        row(&conn, "a", 1, TEN);
        row(&conn, "b", 2, TEN);
        answered_put(&conn, "a", json!({ "count": 1 }));
        hold_copy(&conn).unwrap();
        let held = |conn: &Connection| -> Vec<(String, String)> {
            conn.prepare("SELECT id, body FROM held_rows ORDER BY id")
                .unwrap()
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        let first = held(&conn);
        assert_eq!(first.len(), 2);

        filled(&conn, &[("a", 0, BEFORE)]);
        conn.execute("UPDATE item_tables SET state = 'filling'", [])
            .unwrap();
        let_go_unheld(&conn).unwrap();
        hold_copy(&conn).unwrap();
        assert_eq!(held(&conn), first);
        assert!(kept(&conn).is_empty());

        filled(&conn, &[("a", 0, BEFORE)]);
        keep_lost(&conn, "item", "steps", &Log::default()).unwrap();
        assert_eq!(kept(&conn)[0].3, json!([put("a", 1), put("b", 2)]));
    }

    #[test]
    fn a_table_the_server_holds_whole_keeps_nothing() {
        let conn = copy();
        row(&conn, "a", 1, TEN);
        row(&conn, "b", 2, TEN);
        hold_copy(&conn).unwrap();
        filled(&conn, &[("a", 1, TEN), ("b", 2, TEN)]);
        keep_lost(&conn, "item", "steps", &Log::default()).unwrap();
        assert!(kept(&conn).is_empty());

        // The witness: the same table with one row lost keeps it.
        row(&conn, "c", 3, TEN);
        hold_copy(&conn).unwrap();
        filled(&conn, &[("a", 1, TEN), ("b", 2, TEN)]);
        keep_lost(&conn, "item", "steps", &Log::default()).unwrap();
        assert_eq!(kept(&conn).len(), 1);
    }

    #[test]
    fn a_row_this_device_wrote_since_the_rows_were_set_aside_is_kept_as_the_server_took_it() {
        let conn = copy();
        row(&conn, R, 1, TEN);
        row(&conn, "lost", 2, TEN);
        hold_copy(&conn).unwrap();
        let write = queued(&conn, "w", 1, json!([put(R, 5)]), true);
        let results = [json!({ "id": R, "outcome": "replaced" })];
        keep_receipts(&conn, &write, "b", LATER, &results, false).unwrap();
        fold(&conn, &write, Some(LATER), &results).unwrap();
        conn.execute_batch("UPDATE queue SET verdict = 'accepted'; DELETE FROM rows_laid;")
            .unwrap();
        filled(&conn, &[(R, 5, LATER)]);
        keep_lost(&conn, "item", "steps", &Log::default()).unwrap();
        assert_eq!(kept(&conn)[0].3, json!([put("lost", 2)]));

        // The witness: the server that lost the write is put back to it.
        let conn = copy();
        row(&conn, R, 1, TEN);
        hold_copy(&conn).unwrap();
        let write = queued(&conn, "w", 1, json!([put(R, 5)]), true);
        keep_receipts(&conn, &write, "b", LATER, &results, false).unwrap();
        fold(&conn, &write, Some(LATER), &results).unwrap();
        conn.execute_batch("UPDATE queue SET verdict = 'accepted'; DELETE FROM rows_laid;")
            .unwrap();
        filled(&conn, &[(R, 1, TEN)]);
        keep_lost(&conn, "item", "steps", &Log::default()).unwrap();
        assert_eq!(kept(&conn)[0].3, json!([put(R, 5)]));
    }

    #[test]
    fn a_hold_of_the_unseen_rows_owes_their_table_again_so_it_is_compared() {
        let conn = copy();
        row(&conn, "a", 1, TEN);
        receipt(&conn, "a", TEN, false, false);
        hold_unseen(&conn, None).unwrap();
        let state: String = conn
            .query_row("SELECT state FROM item_tables", [], |row| row.get(0))
            .unwrap();
        assert_eq!(state, "owed");
        filled(&conn, &[]);
        keep_lost(&conn, "item", "steps", &Log::default()).unwrap();
        assert_eq!(kept(&conn)[0].3, json!([put("a", 1)]));
    }

    #[test]
    fn a_table_of_an_item_a_create_waits_for_or_past_its_cap_is_not_set_aside() {
        let conn = copy();
        row(&conn, "a", 1, TEN);
        conn.execute("UPDATE item_tables SET state = 'online'", [])
            .unwrap();
        hold_copy(&conn).unwrap();
        let held = |conn: &Connection| -> i64 {
            conn.query_row("SELECT COUNT(*) FROM held_rows", [], |row| row.get(0))
                .unwrap()
        };
        assert_eq!(held(&conn), 0);
        // The witness: the same table held whole is set aside.
        conn.execute("UPDATE item_tables SET state = 'whole'", [])
            .unwrap();
        hold_copy(&conn).unwrap();
        assert_eq!(held(&conn), 1);

        conn.execute("UPDATE item_tables SET state = 'online'", [])
            .unwrap();
        let_go_unheld(&conn).unwrap();
        assert_eq!(held(&conn), 0);
    }

    #[test]
    fn kept_rows_go_ahead_of_the_writes_waiting_on_the_table_and_withdrawing_them_refuses_none() {
        let conn = copy();
        waiting(&conn, "first", 10, None, "a");
        waiting(&conn, "second", 11, Some("first"), "a");
        let ids = row_writes::keep(
            &conn,
            "item",
            "steps",
            &[Op::Put {
                id: "a".into(),
                values: json!({ "count": 1 }).as_object().unwrap().clone(),
            }],
        )
        .unwrap();
        let [kept_id] = ids.as_slice() else {
            panic!("{ids:?}")
        };
        let follows = |id: &str| -> Option<String> {
            store::queued_write(&conn, id).unwrap().unwrap().follows
        };
        assert_eq!(follows("first").as_deref(), Some(kept_id.as_str()));
        assert_eq!(follows("second").as_deref(), Some("first"));
        let laid: i64 = conn
            .query_row(
                "SELECT seq FROM rows_laid WHERE write_id = ?1",
                [kept_id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(laid < 10, "laid beneath the waiting writes at {laid}");

        let kept_write = store::queued_write(&conn, kept_id).unwrap().unwrap();
        let held = store::held_for(&conn, kept_id).unwrap();
        assert!(held.is_empty(), "{held:?}");
        store::withdraw(&conn, &kept_write, &held).unwrap();
        for id in ["first", "second"] {
            let write = store::queued_write(&conn, id).unwrap().unwrap();
            assert_eq!(write.verdict, None, "{id}");
        }
    }

    /// With `MARFA_TEST_RESTORED_ROWS_BENCH` set to a row count, prints how long
    /// each step takes at that size; run it in a release build:
    ///
    /// ```sh
    /// MARFA_TEST_RESTORED_ROWS_BENCH=100000 cargo nextest run --release -p marfa-core restored_rows_bench --no-capture
    /// ```
    #[test]
    fn restored_rows_bench_times_the_comparison() {
        let rows: usize = std::env::var("MARFA_TEST_RESTORED_ROWS_BENCH")
            .ok()
            .and_then(|rows| rows.parse().ok())
            .unwrap_or(1_000);
        let conn = copy();
        let tx = conn.unchecked_transaction().unwrap();
        for at in 0..rows {
            row(&tx, &format!("row-{at:06}"), at as i64, TEN);
        }
        tx.commit().unwrap();
        let timed = |label: &str, step: &dyn Fn(&Connection)| {
            let tx = conn.unchecked_transaction().unwrap();
            let started = std::time::Instant::now();
            step(&tx);
            let took = started.elapsed();
            tx.commit().unwrap();
            println!(
                "{rows:>7} rows  {label:<52} {:>9.1} ms",
                took.as_secs_f64() * 1000.0
            );
        };
        timed("lay the queue and judge the cap", &|tx| {
            row_writes::lay_table(tx, "item", "steps").unwrap();
            crate::tables::past_cap(tx, "item", "steps").unwrap();
        });
        timed("compare, nothing set aside", &|tx| {
            keep_lost(tx, "item", "steps", &Log::default()).unwrap();
        });
        timed("set aside every row", &|tx| hold_copy(tx).unwrap());
        timed("compare every row, the server holds them all", &|tx| {
            keep_lost(tx, "item", "steps", &Log::default()).unwrap();
        });
        assert!(kept(&conn).is_empty());
        hold_copy(&conn).unwrap();
        conn.execute("DELETE FROM table_rows", []).unwrap();
        timed("compare every row, the server holds none", &|tx| {
            keep_lost(tx, "item", "steps", &Log::default()).unwrap();
        });
        assert_eq!(
            kept(&conn).len(),
            rows.div_ceil(marfa_rules::rows::MAX_OPERATIONS)
        );
    }

    #[test]
    fn kept_rows_beyond_one_request_are_split_in_order() {
        let conn = copy();
        let most = marfa_rules::rows::MAX_OPERATIONS;
        let ops: Vec<Op> = (0..=most)
            .map(|at| Op::Delete {
                id: format!("row-{at:05}"),
                version: None,
            })
            .collect();
        let ids = row_writes::keep(&conn, "item", "steps", &ops).unwrap();
        assert_eq!(ids.len(), 2);
        let written = kept(&conn);
        assert_eq!(written[0].3.as_array().unwrap().len(), most);
        assert_eq!(written[1].2.as_deref(), Some(ids[0].as_str()));
    }

    #[test]
    fn kept_rows_take_the_places_in_the_queue_of_the_unsent_row_writes_to_their_table() {
        let conn = copy();
        waiting(&conn, "first", 1, None, "a");
        waiting(&conn, "second", 2, Some("first"), "a");
        let delete = Op::Delete {
            id: "b".into(),
            version: None,
        };
        let ids = row_writes::keep(&conn, "item", "steps", &[delete]).unwrap();
        let order: Vec<(String, Option<String>)> = conn
            .prepare("SELECT id, follows FROM queue ORDER BY seq")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            order,
            vec![
                (ids[0].clone(), None),
                ("first".into(), Some(ids[0].clone())),
                ("second".into(), Some("first".into())),
            ]
        );
    }

    #[test]
    fn kept_rows_sent_first_still_number_above_the_writes_queued_before_them() {
        let conn = copy();
        waiting(&conn, "first", 1, None, "a");
        waiting(&conn, "second", 2, Some("first"), "a");
        let given = |id: &str| store::queued_write(&conn, id).unwrap().unwrap().seq;
        let before = [given("first"), given("second")];
        let ops: Vec<Op> = (0..=marfa_rules::rows::MAX_OPERATIONS)
            .map(|at| Op::Delete {
                id: format!("row-{at:05}"),
                version: None,
            })
            .collect();
        let kept = row_writes::keep(&conn, "item", "steps", &ops).unwrap();
        let queue = store::queued_writes(&conn).unwrap();
        let sent_order: Vec<&str> = queue.iter().map(|write| write.id.as_str()).collect();
        // The witness: the kept writes go ahead of the two queued before them.
        assert_eq!(
            sent_order,
            [kept[0].as_str(), kept[1].as_str(), "first", "second"]
        );
        let write = |id: &str| queue.iter().find(|write| write.id == id).unwrap();
        let (first, second) = (write("first"), write("second"));
        let (one, two) = (write(&kept[0]), write(&kept[1]));
        assert_eq!(
            [first.seq, second.seq],
            before,
            "a write queued before the kept ones lost the number it was given, which a kept write now holds"
        );
        assert!(
            first.seq < second.seq && second.seq < one.seq && one.seq < two.seq,
            "the numbers do not rise in the order the writes were queued: {:?}",
            [first.seq, second.seq, one.seq, two.seq]
        );
        for kept in [one, two] {
            assert!(
                kept.answered_after_seq >= Some(second.seq),
                "the second write was queued before the kept write's answer, yet numbers above the {:?} it recorded",
                kept.answered_after_seq
            );
        }
        let next = store::enqueue(
            &conn,
            &store::NewWrite {
                kind: WriteKind::UploadBlob,
                item_id: None,
                to_id: None,
                edge_id: None,
                namespace: None,
                tag: None,
                blob: Some("a-blob"),
                base_version: None,
                payload: "{}",
                depends_on: &[],
            },
        )
        .unwrap();
        assert!(
            next.seq > two.seq,
            "the next write took {}, a number already given",
            next.seq
        );
    }

    #[test]
    fn an_unsent_row_write_waits_while_its_table_is_set_aside_and_not_yet_compared() {
        let conn = copy();
        waiting(&conn, "w", 1, None, "a");
        let holds = |conn: &Connection| {
            let write = store::queued_write(conn, "w").unwrap().unwrap();
            holds_back(conn, &write).unwrap()
        };
        assert!(!holds(&conn), "a table not set aside holds nothing back");
        mark(&conn, "item", "steps", false).unwrap();
        assert!(holds(&conn));
        conn.execute("DELETE FROM item_tables", []).unwrap();
        assert!(holds(&conn));
        conn.execute(
            "INSERT INTO item_tables (item_id, name, state) VALUES ('item', 'steps', 'online')",
            [],
        )
        .unwrap();
        assert!(!holds(&conn), "a table held past its cap is never compared");
        conn.execute("UPDATE item_tables SET state = 'filling'", [])
            .unwrap();
        assert!(holds(&conn));
        conn.execute("UPDATE queue SET sent = 1", []).unwrap();
        assert!(!holds(&conn), "a sent write is laid on the rows instead");
    }

    #[test]
    fn a_kept_write_refused_as_changed_is_not_laid_over_what_a_second_restore_lost() {
        let conn = copy();
        let refused = queued(&conn, "kept", 1, json!([put(R, 1)]), true);
        conn.execute(
            "UPDATE queue SET verdict = 'blocked', reason = 'server_restored'",
            [],
        )
        .unwrap();
        let later = queued(&conn, "later", 2, json!([put(R, 2)]), true);
        let results = [json!({ "id": R, "outcome": "replaced" })];
        keep_receipts(&conn, &later, "b", TEN, &results, false).unwrap();
        conn.execute("DELETE FROM queue WHERE id = 'later'", [])
            .unwrap();
        hold_copy(&conn).unwrap();
        server_row(&conn, R, json!({ "count": 0 }), BEFORE);
        keep_lost(&conn, "item", "steps", &Log::of(&[("b", Logged::Lost)])).unwrap();
        let ops: Vec<Value> = kept(&conn).into_iter().map(|kept| kept.3).collect();
        assert_eq!(
            ops,
            [refused.body["operations"].clone(), json!([put(R, 2)])]
        );

        // The witness: a third restore finds nothing more to keep of the write the queue now holds.
        hold_copy(&conn).unwrap();
        keep_lost(&conn, "item", "steps", &Log::of(&[("b", Logged::Lost)])).unwrap();
        assert_eq!(kept(&conn).len(), 2);
    }

    #[test]
    fn a_table_behind_a_kept_create_keeps_its_answers_when_a_restore_is_found_elsewhere() {
        let conn = copy();
        let write = queued(&conn, "w", 1, json!([put(R, 5)]), true);
        let results = [json!({ "id": R, "outcome": "created" })];
        keep_receipts(&conn, &write, "b", TEN, &results, false).unwrap();
        conn.execute("DELETE FROM queue", []).unwrap();
        hold_unseen(&conn, None).unwrap();
        passed(&conn).unwrap();
        // The item goes back as a create the person has yet to release.
        conn.execute(
            "INSERT INTO queue (seq, id, kind, item_id, idempotency_key, payload, sent, queued_at, verdict, reason)
             VALUES (2, 'create', 'create_item', 'item', 'create', '{}', 0, 'at', 'blocked', 'server_restored')",
            [],
        )
        .unwrap();
        hold_copy(&conn).unwrap();
        keep_lost(&conn, "item", "steps", &Log::default()).unwrap();
        let ops: Vec<Value> = kept(&conn).into_iter().map(|kept| kept.3).collect();
        assert!(ops.contains(&json!([put(R, 5)])), "{ops:?}");
    }

    #[test]
    fn the_check_at_the_head_judges_a_write_a_later_shown_one_of_its_row_followed() {
        use crate::scripted::{Scripted, json as answer};
        for listed in [&["first", "second"][..], &["second"][..]] {
            let server = Scripted::start();
            let core = crate::stop_tests::copy(&server);
            for (write, ord, seen) in [("first", 1, false), ("second", 2, true)] {
                core.conn()
                    .unwrap()
                    .execute(
                        "INSERT INTO row_receipts
                           (write_id, item_id, name, id, batch, at, removal, answered_at, seen, ord)
                         VALUES (?1, 'item', 'steps', 'r', ?1, ?2, 0, ?3, ?4, ?5)",
                        params![write, TEN, store::now_millis(), seen, ord],
                    )
                    .unwrap();
            }
            let batches: Vec<Value> = listed
                .iter()
                .map(|id| json!({ "id": id, "at": TEN }))
                .chain([json!({ "id": "older", "at": BEFORE })])
                .collect();
            let page = json!({ "data": batches, "next_cursor": null }).to_string();
            server.on("/items/item/tables/steps/batches", vec![answer(200, &page)]);
            let http = core.http().unwrap();
            let found = lost(&core, http, &AtomicBool::new(false), i64::MAX, true).unwrap();
            assert_eq!(found, listed.len() == 1, "{listed:?}");
            let unseen = store::restored::any_unseen(&core.conn().unwrap()).unwrap();
            assert_eq!(unseen, found, "{listed:?}");
        }
    }

    #[test]
    fn what_goes_back_is_what_the_lost_writes_left_under_the_later_ones_the_server_holds() {
        use Logged::{Held, Lost, Unsaid};
        let set = |values: Value| values.as_object().unwrap().clone();
        let patch = |values: Value| Effect::Patch(set(values));
        let put = |values: Value| Effect::Put(Some(set(values)));
        type Writes = Vec<(&'static str, Effect, Option<&'static str>, Logged)>;
        let cases: Vec<(&str, Writes, Option<Effect>)> = vec![
            (
                "a held patch takes only its own columns",
                vec![
                    (
                        "a",
                        patch(json!({ "count": 5, "note": "lost" })),
                        None,
                        Lost,
                    ),
                    ("b", patch(json!({ "count": 7 })), None, Held),
                ],
                Some(patch(json!({ "note": "lost" }))),
            ),
            (
                "a held patch is laid on a lost put",
                vec![
                    ("a", put(json!({ "count": 5, "note": "lost" })), None, Lost),
                    ("b", patch(json!({ "count": null })), None, Held),
                ],
                Some(put(json!({ "note": "lost" }))),
            ),
            (
                "a held put cancels what was lost before it",
                vec![
                    ("a", patch(json!({ "note": "lost" })), None, Lost),
                    ("b", put(json!({ "count": 7 })), None, Held),
                ],
                None,
            ),
            (
                "a held delete cancels it too, and only that",
                vec![
                    ("a", put(json!({ "count": 5 })), None, Lost),
                    ("b", Effect::Delete, None, Held),
                    ("c", put(json!({ "count": 6 })), None, Lost),
                ],
                Some(put(json!({ "count": 6 }))),
            ),
            (
                "a lost undo takes back a lost write",
                vec![
                    ("a", patch(json!({ "note": "kept" })), None, Lost),
                    ("b", patch(json!({ "note": "undone" })), None, Lost),
                    (
                        "c",
                        put(json!({ "count": 1, "note": "kept" })),
                        Some("b"),
                        Lost,
                    ),
                ],
                Some(patch(json!({ "note": "kept" }))),
            ),
            (
                "a lost redo brings it back",
                vec![
                    ("a", patch(json!({ "note": "redone" })), None, Lost),
                    ("b", put(json!({ "count": 1 })), Some("a"), Lost),
                    (
                        "c",
                        put(json!({ "count": 1, "note": "redone" })),
                        Some("b"),
                        Lost,
                    ),
                ],
                Some(patch(json!({ "note": "redone" }))),
            ),
            (
                "a lost undo of a held write is what it left",
                vec![
                    ("a", patch(json!({ "count": 5 })), None, Held),
                    ("b", put(json!({ "count": 1 })), Some("a"), Lost),
                ],
                Some(put(json!({ "count": 1 }))),
            ),
            (
                "a held undo of the write that covered a lost one uncovers it",
                vec![
                    ("a", patch(json!({ "note": "lost" })), None, Lost),
                    ("b", put(json!({ "count": 7 })), None, Held),
                    ("c", put(json!({ "count": 1 })), Some("b"), Held),
                ],
                Some(patch(json!({ "note": "lost" }))),
            ),
            (
                "a held undo of a batch before a lost write leaves the lost write",
                vec![
                    ("a", patch(json!({ "count": 5 })), None, Held),
                    ("b", patch(json!({ "note": "lost" })), None, Lost),
                    ("c", Effect::Delete, Some("a"), Held),
                    ("d", put(json!({ "count": 0 })), Some("theirs"), Held),
                ],
                Some(patch(json!({ "note": "lost" }))),
            ),
            (
                "a write that changed nothing lies over a lost one, and is no loss of its own",
                vec![
                    (
                        "a",
                        patch(json!({ "count": 5, "note": "lost" })),
                        None,
                        Lost,
                    ),
                    ("", patch(json!({ "count": 1 })), None, Held),
                ],
                Some(patch(json!({ "count": 1, "note": "lost" }))),
            ),
            (
                "an undo takes back what changed nothing after the write it undoes",
                vec![
                    ("a", patch(json!({ "note": "lost" })), None, Lost),
                    ("b", put(json!({ "count": 7 })), None, Lost),
                    ("", put(json!({ "count": 7 })), None, Held),
                    ("c", put(json!({ "note": "lost" })), Some("b"), Lost),
                ],
                Some(patch(json!({ "note": "lost" }))),
            ),
            (
                "an undo the log says nothing of left what the copy shows",
                vec![("a", put(json!({ "count": 1 })), Some("theirs"), Unsaid)],
                Some(Effect::Put(None)),
            ),
        ];
        for (case, writes, left) in cases {
            let receipts: Vec<Receipt> = writes
                .iter()
                .map(|(batch, effect, undoes, _)| Receipt {
                    id: "r".into(),
                    batch: batch.to_string(),
                    at: TEN.into(),
                    answered_at: 0,
                    seen: false,
                    passed: false,
                    effect: effect.clone(),
                    fingerprint: None,
                    undoes: undoes.map(str::to_string),
                })
                .collect();
            let judged: Vec<(&str, Logged)> =
                writes.iter().map(|write| (write.0, write.3)).collect();
            let log = Log::of(&judged);
            let lost = lost_of(&receipts, |receipt| log.says(&receipt.batch));
            assert_eq!(lost.map(|lost| lost.effect), left, "{case}");
        }
    }
}
