use std::collections::BTreeSet;

use rusqlite::{OptionalExtension, Row, Transaction, params};

use crate::app::clock::{Stamp, Unread, readable};
use crate::app::refusal::Result;

pub struct Endpoint {
    pub id: String,
    pub token_last4: String,
    pub label: Option<String>,
    pub duplicate_header: Option<String>,
    pub created_at: String,
    pub retired_at: Option<String>,
}

pub struct Delivery {
    pub seq: i64,
    pub id: String,
    pub endpoint_id: String,
    pub received_at: String,
    pub method: String,
    pub query: String,
    pub headers: Vec<(String, String)>,
    pub size: i64,
    pub sha256: String,
    pub dedupe_key: Option<String>,
    pub handled_at: Option<String>,
    pub outcome: Option<String>,
}

pub struct Target {
    pub endpoint_id: String,
    pub connector_id: String,
    pub source: String,
    pub duplicate_header: Option<String>,
}

pub struct Tally {
    pub pending: i64,
    pub pending_bytes: i64,
    pub pending_charge: i64,
    pub retained: i64,
    pub retained_bytes: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Need {
    pub count: i64,
    pub bytes: i64,
}

pub struct Fresh<'a> {
    pub id: &'a str,
    pub source: &'a str,
    pub token_hash: &'a str,
    pub token_last4: &'a str,
    pub label: Option<&'a str>,
    pub duplicate_header: Option<&'a str>,
    pub at: &'a str,
}

pub struct Receipt<'a> {
    pub id: &'a str,
    pub endpoint_id: &'a str,
    pub source: &'a str,
    pub at: &'a str,
    pub query: &'a str,
    pub headers: &'a str,
    pub size: i64,
    pub sha256: &'a str,
    pub dedupe_key: Option<&'a str>,
    pub charge: i64,
}

fn unread(row: &Row<'_>, column: &str, what: &str) -> rusqlite::Error {
    let index = row.as_ref().column_index(column).unwrap_or(0);
    rusqlite::Error::FromSqlConversionFailure(
        index,
        rusqlite::types::Type::Text,
        format!("{column} is not {what}").into(),
    )
}

/// A stored time that does not read is a fault, never a default.
fn moment(row: &Row<'_>, column: &str) -> rusqlite::Result<String> {
    row.get::<_, Stamp>(column).map(Stamp::text)
}

fn optional_moment(row: &Row<'_>, column: &str) -> rusqlite::Result<Option<String>> {
    Ok(row.get::<_, Option<Stamp>>(column)?.map(Stamp::text))
}

fn endpoint(row: &Row<'_>) -> rusqlite::Result<Endpoint> {
    Ok(Endpoint {
        id: row.get("id")?,
        token_last4: row.get("token_last4")?,
        label: row.get("label")?,
        duplicate_header: row.get("duplicate_header")?,
        created_at: moment(row, "created_at")?,
        retired_at: optional_moment(row, "retired_at")?,
    })
}

fn delivery(row: &Row<'_>) -> rusqlite::Result<Delivery> {
    let headers: String = row.get("headers")?;
    Ok(Delivery {
        seq: row.get("seq")?,
        id: row.get("id")?,
        endpoint_id: row.get("endpoint_id")?,
        received_at: moment(row, "received_at")?,
        method: row.get("method")?,
        query: row.get("query")?,
        headers: serde_json::from_str(&headers)
            .map_err(|_| unread(row, "headers", "a list of pairs"))?,
        size: row.get("size")?,
        sha256: row.get("sha256")?,
        dedupe_key: row.get("dedupe_key")?,
        handled_at: optional_moment(row, "handled_at")?,
        outcome: row.get("outcome")?,
    })
}

pub fn bind(tx: &Transaction<'_>, source: &str, connector_id: &str) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO inbound_sources (source, connector_id) VALUES (?1, ?2) \
         ON CONFLICT (source) DO UPDATE SET connector_id = ?2",
    )?
    .execute(params![source, connector_id])?;
    Ok(())
}

pub fn kept_for(tx: &Transaction<'_>, source: &str) -> Result<bool> {
    Ok(tx
        .prepare_cached(
            "SELECT 1 FROM inbound_sources WHERE source = ?1 \
             UNION ALL SELECT 1 FROM inbound_endpoints WHERE source = ?1 LIMIT 1",
        )?
        .exists([source])?)
}

pub fn sources(tx: &Transaction<'_>) -> Result<BTreeSet<String>> {
    let mut statement = tx.prepare_cached(
        "SELECT source FROM inbound_sources UNION SELECT source FROM inbound_endpoints",
    )?;
    let rows = statement.query_map([], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn holds(tx: &Transaction<'_>, source: &str, connector_id: &str) -> Result<bool> {
    Ok(tx
        .prepare_cached("SELECT 1 FROM inbound_sources WHERE source = ?1 AND connector_id = ?2")?
        .exists(params![source, connector_id])?)
}

/// Excludes retired endpoints and revoked keys; the caller checks expiry.
pub fn target(tx: &Transaction<'_>, token_hash: &str) -> Result<Option<(Target, Option<String>)>> {
    Ok(tx
        .prepare_cached(
            "SELECT e.id, e.source, e.duplicate_header, s.connector_id, k.expires_at \
             FROM inbound_endpoints e \
             JOIN inbound_sources s ON s.source = e.source \
             JOIN connectors c ON c.id = s.connector_id \
             JOIN api_keys k ON k.id = c.key_id \
             WHERE e.token_hash = ?1 AND e.retired_at IS NULL AND k.revoked_at IS NULL",
        )?
        .query_row([token_hash], |row| {
            Ok((
                Target {
                    endpoint_id: row.get("id")?,
                    connector_id: row.get("connector_id")?,
                    source: row.get("source")?,
                    duplicate_header: row.get("duplicate_header")?,
                },
                optional_moment(row, "expires_at")?,
            ))
        })
        .optional()?)
}

pub fn live_endpoints(tx: &Transaction<'_>, source: &str) -> Result<i64> {
    Ok(tx
        .prepare_cached(
            "SELECT COUNT(*) FROM inbound_endpoints WHERE source = ?1 AND retired_at IS NULL",
        )?
        .query_row([source], |row| row.get(0))?)
}

pub fn insert_endpoint(tx: &Transaction<'_>, fresh: &Fresh<'_>) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO inbound_endpoints (id, source, token_hash, token_last4, label, \
         duplicate_header, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?
    .execute(params![
        fresh.id,
        fresh.source,
        fresh.token_hash,
        fresh.token_last4,
        fresh.label,
        fresh.duplicate_header,
        fresh.at
    ])?;
    Ok(())
}

pub fn endpoints(tx: &Transaction<'_>, source: &str) -> Result<Vec<Endpoint>> {
    let mut statement =
        tx.prepare_cached("SELECT * FROM inbound_endpoints WHERE source = ?1 ORDER BY seq DESC")?;
    let rows = statement.query_map([source], endpoint)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn endpoints_hashed(tx: &Transaction<'_>, source: &str) -> Result<Vec<(Endpoint, String)>> {
    let mut statement =
        tx.prepare_cached("SELECT * FROM inbound_endpoints WHERE source = ?1 ORDER BY seq DESC")?;
    let rows = statement.query_map([source], |row| Ok((endpoint(row)?, row.get("token_hash")?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn endpoint_hashed(
    tx: &Transaction<'_>,
    source: &str,
    id: &str,
) -> Result<Option<(Endpoint, String)>> {
    Ok(tx
        .prepare_cached("SELECT * FROM inbound_endpoints WHERE source = ?1 AND id = ?2")?
        .query_row(params![source, id], |row| {
            Ok((endpoint(row)?, row.get("token_hash")?))
        })
        .optional()?)
}

pub fn unhandled_ids(tx: &Transaction<'_>, source: &str) -> Result<Vec<String>> {
    let mut statement = tx.prepare_cached(
        "SELECT id FROM inbound_deliveries WHERE source = ?1 AND handled_at IS NULL ORDER BY seq",
    )?;
    let rows = statement.query_map([source], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn unhandled_on(tx: &Transaction<'_>, endpoint_id: &str) -> Result<i64> {
    Ok(tx
        .prepare_cached(
            "SELECT COUNT(*) FROM inbound_deliveries WHERE endpoint_id = ?1 AND handled_at IS NULL",
        )?
        .query_row([endpoint_id], |row| row.get(0))?)
}

pub fn endpoint_of(tx: &Transaction<'_>, source: &str, id: &str) -> Result<Option<Endpoint>> {
    Ok(tx
        .prepare_cached("SELECT * FROM inbound_endpoints WHERE source = ?1 AND id = ?2")?
        .query_row(params![source, id], endpoint)
        .optional()?)
}

pub fn retire(tx: &Transaction<'_>, id: &str, at: &str) -> Result<()> {
    tx.prepare_cached("UPDATE inbound_endpoints SET retired_at = ?2 WHERE id = ?1")?
        .execute(params![id, at])?;
    Ok(())
}

pub fn tally(tx: &Transaction<'_>, source: &str) -> Result<Tally> {
    Ok(tx
        .prepare_cached(
            "SELECT COUNT(CASE WHEN handled_at IS NULL THEN 1 END), \
             COALESCE(SUM(CASE WHEN handled_at IS NULL THEN size END), 0), \
             COALESCE(SUM(CASE WHEN handled_at IS NULL THEN charge END), 0), \
             COUNT(*), COALESCE(SUM(charge), 0) \
             FROM inbound_deliveries WHERE source = ?1",
        )?
        .query_row([source], |row| {
            Ok(Tally {
                pending: row.get(0)?,
                pending_bytes: row.get(1)?,
                pending_charge: row.get(2)?,
                retained: row.get(3)?,
                retained_bytes: row.get(4)?,
            })
        })?)
}

const OLDEST_HANDLED: &str = "SELECT seq, charge FROM inbound_deliveries \
     WHERE source = ?1 AND handled_at IS NOT NULL ORDER BY handled_at, seq";

/// Most deliveries one receipt or one run of the cleanup job removes.
pub const BATCH: i64 = 500;

pub struct Covered {
    pub seqs: Vec<i64>,
    pub met: bool,
}

fn covering(
    rows: impl Iterator<Item = rusqlite::Result<(i64, i64)>>,
    need: Need,
    mut admit: impl FnMut(i64) -> bool,
) -> rusqlite::Result<Covered> {
    let (mut count, mut bytes) = (0i64, 0i64);
    let mut seqs = Vec::new();
    let met = |count: i64, bytes: i64| count >= need.count && bytes >= need.bytes;
    for row in rows {
        if met(count, bytes) {
            break;
        }
        let (seq, charge) = row?;
        if !admit(charge) {
            return Ok(Covered { seqs, met: false });
        }
        seqs.push(seq);
        count = count.saturating_add(1);
        bytes = bytes.saturating_add(charge);
    }
    Ok(Covered {
        met: met(count, bytes),
        seqs,
    })
}

/// The oldest handled deliveries of `source` that cover `need`, stopping short when `admit` refuses one.
pub fn handled_covering(
    tx: &Transaction<'_>,
    source: &str,
    need: Need,
    admit: impl FnMut(i64) -> bool,
) -> Result<Covered> {
    let mut statement = tx.prepare_cached(OLDEST_HANDLED)?;
    let rows = statement.query_map([source], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(covering(rows, need, admit)?)
}

/// Removes the oldest handled deliveries that cover `need`, or none when more than `BATCH` would be needed.
pub fn evict_handled(tx: &Transaction<'_>, source: &str, need: Need) -> Result<bool> {
    if need == Need::default() {
        return Ok(true);
    }
    let mut left = BATCH;
    let covered = handled_covering(tx, source, need, |_| {
        left -= 1;
        left >= 0
    })?;
    if !covered.met {
        return Ok(false);
    }
    for seq in covered.seqs {
        remove(tx, seq)?;
    }
    Ok(true)
}

pub struct Over {
    pub source: String,
    pub need: Need,
}

const OVER_LIMIT: &str = "SELECT source, COUNT(*), COALESCE(SUM(charge), 0) \
     FROM inbound_deliveries GROUP BY source \
     HAVING COUNT(handled_at) > 0 AND (COUNT(*) > ?1 OR COALESCE(SUM(charge), 0) > ?2) \
     ORDER BY source";

/// The sources with a handled delivery that retain more deliveries or bytes than the limits allow.
pub fn over_limit(tx: &Transaction<'_>, count_limit: i64, bytes_limit: i64) -> Result<Vec<Over>> {
    let mut statement = tx.prepare_cached(OVER_LIMIT)?;
    let rows = statement.query_map(params![count_limit, bytes_limit], |row| {
        let (count, bytes): (i64, i64) = (row.get(1)?, row.get(2)?);
        Ok(Over {
            source: row.get(0)?,
            need: Need {
                count: count.saturating_sub(count_limit).max(0),
                bytes: bytes.saturating_sub(bytes_limit).max(0),
            },
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn insert_delivery(tx: &Transaction<'_>, receipt: &Receipt<'_>) -> Result<i64> {
    tx.prepare_cached(
        "INSERT INTO inbound_deliveries (id, endpoint_id, source, received_at, method, query, \
         headers, size, sha256, dedupe_key, charge) \
         VALUES (?1, ?2, ?3, ?4, 'POST', ?5, ?6, ?7, ?8, ?9, ?10)",
    )?
    .execute(params![
        receipt.id,
        receipt.endpoint_id,
        receipt.source,
        receipt.at,
        receipt.query,
        receipt.headers,
        receipt.size,
        receipt.sha256,
        receipt.dedupe_key,
        receipt.charge
    ])?;
    Ok(tx.last_insert_rowid())
}

pub fn insert_body(tx: &Transaction<'_>, delivery_seq: i64, body: &[u8]) -> Result<()> {
    tx.prepare_cached("INSERT INTO inbound_bodies (delivery_seq, body) VALUES (?1, ?2)")?
        .execute(params![delivery_seq, body])?;
    Ok(())
}

pub fn deliveries_page(
    tx: &Transaction<'_>,
    source: &str,
    state: Option<bool>,
    endpoint_id: Option<&str>,
    after: Option<(&str, i64)>,
    limit: i64,
) -> Result<Vec<Delivery>> {
    let (received, seq) = after.unwrap_or(("", 0));
    let mut statement = tx.prepare_cached(
        "SELECT * FROM inbound_deliveries WHERE source = ?1 \
         AND (?2 IS NULL OR (handled_at IS NOT NULL) = ?2) \
         AND (?3 IS NULL OR endpoint_id = ?3) \
         AND (received_at > ?4 OR (received_at = ?4 AND seq > ?5)) \
         ORDER BY received_at, seq LIMIT ?6",
    )?;
    let rows = statement.query_map(
        params![
            source,
            state.map(i64::from),
            endpoint_id,
            received,
            seq,
            limit
        ],
        delivery,
    )?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn delivery_of(tx: &Transaction<'_>, source: &str, id: &str) -> Result<Option<Delivery>> {
    Ok(tx
        .prepare_cached("SELECT * FROM inbound_deliveries WHERE source = ?1 AND id = ?2")?
        .query_row(params![source, id], delivery)
        .optional()?)
}

pub fn body(tx: &Transaction<'_>, source: &str, id: &str) -> Result<Option<Vec<u8>>> {
    Ok(tx
        .prepare_cached(
            "SELECT b.body FROM inbound_bodies b \
             JOIN inbound_deliveries d ON d.seq = b.delivery_seq \
             WHERE d.source = ?1 AND d.id = ?2",
        )?
        .query_row(params![source, id], |row| row.get(0))
        .optional()?)
}

pub fn original(
    tx: &Transaction<'_>,
    endpoint_id: &str,
    dedupe_key: &str,
) -> Result<Option<(String, Option<String>)>> {
    Ok(tx
        .prepare_cached(
            "SELECT id, outcome FROM inbound_deliveries WHERE endpoint_id = ?1 AND dedupe_key = ?2 \
             ORDER BY received_at, seq LIMIT 1",
        )?
        .query_row(params![endpoint_id, dedupe_key], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?)
}

pub fn mark(tx: &Transaction<'_>, id: &str, at: &str, outcome: &str) -> Result<()> {
    tx.prepare_cached(
        "UPDATE inbound_deliveries SET handled_at = ?2, outcome = ?3 \
         WHERE id = ?1 AND handled_at IS NULL",
    )?
    .execute(params![id, at, outcome])?;
    Ok(())
}

pub struct Expired {
    pub seq: i64,
    pub charge: i64,
}

pub const UNREAD_HANDLED: Unread<'static> = Unread {
    table: "inbound_deliveries",
    time: "handled_at",
    scope: "handled_at IS NOT NULL",
};

pub const UNREAD_PENDING: Unread<'static> = Unread {
    table: "inbound_deliveries",
    time: "received_at",
    scope: "handled_at IS NULL",
};

pub fn expired(
    tx: &Transaction<'_>,
    handled_before: Option<&str>,
    pending_before: Option<&str>,
    limit: i64,
) -> Result<Vec<Expired>> {
    let mut statement = tx.prepare_cached(&format!(
        "SELECT seq, charge FROM ( \
           SELECT * FROM (SELECT seq, charge, handled_at AS aged FROM inbound_deliveries \
             WHERE {handled} AND handled_at < ?1 ORDER BY handled_at, seq LIMIT ?3) \
           UNION ALL \
           SELECT * FROM (SELECT seq, charge, received_at AS aged FROM inbound_deliveries \
             WHERE handled_at IS NULL AND {received} AND received_at < ?2 \
             ORDER BY received_at, seq LIMIT ?3) \
         ) ORDER BY aged, seq LIMIT ?3",
        handled = readable("handled_at"),
        received = readable("received_at"),
    ))?;
    let rows = statement.query_map(params![handled_before, pending_before, limit], |row| {
        Ok(Expired {
            seq: row.get(0)?,
            charge: row.get(1)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn remove(tx: &Transaction<'_>, seq: i64) -> Result<()> {
    tx.prepare_cached("DELETE FROM inbound_deliveries WHERE seq = ?1")?
        .execute([seq])?;
    Ok(())
}

pub fn any_expired(
    tx: &Transaction<'_>,
    handled_before: Option<&str>,
    pending_before: Option<&str>,
) -> Result<bool> {
    Ok(tx
        .prepare_cached(&format!(
            "SELECT EXISTS (SELECT 1 FROM inbound_deliveries WHERE {handled} \
               AND handled_at < ?1) \
             OR EXISTS (SELECT 1 FROM inbound_deliveries WHERE handled_at IS NULL \
               AND {received} AND received_at < ?2)",
            handled = readable("handled_at"),
            received = readable("received_at"),
        ))?
        .query_row(params![handled_before, pending_before], |row| row.get(0))?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn database() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&db).unwrap();
        db.pragma_update(None, "foreign_keys", false).unwrap();
        db
    }

    fn put(db: &Connection, source: &str, handled_at: Option<&str>, charge: i64) -> i64 {
        db.query_row(
            "INSERT INTO inbound_deliveries (id, endpoint_id, source, received_at, method, \
                 query, headers, size, sha256, charge, handled_at, outcome) \
                 VALUES (lower(hex(randomblob(8))), 'e', ?1, '2026-01-01T00:00:00.000Z', 'POST', \
                 '', '[]', 0, ?2, ?3, ?4, ?5) RETURNING seq",
            params![
                source,
                "0".repeat(64),
                charge,
                handled_at,
                handled_at.map(|_| "processed")
            ],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn kept(db: &Connection, source: &str) -> Vec<i64> {
        let mut statement = db
            .prepare("SELECT seq FROM inbound_deliveries WHERE source = ?1 ORDER BY seq")
            .unwrap();
        statement
            .query_map([source], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    fn evict(db: &mut Connection, source: &str, need: Need) -> (bool, Vec<i64>) {
        let tx = db.transaction().unwrap();
        let made = evict_handled(&tx, source, need).unwrap();
        tx.commit().unwrap();
        (made, kept(db, source))
    }

    const T1: &str = "2026-01-02T00:00:00.000Z";
    const T2: &str = "2026-01-03T00:00:00.000Z";
    const T3: &str = "2026-01-04T00:00:00.000Z";

    #[test]
    fn the_oldest_handled_go_first_by_handling_time_then_arrival() {
        let mut db = database();
        let late = put(&db, "a", Some(T2), 1);
        put(&db, "a", Some(T1), 1);
        let tied_first = put(&db, "a", Some(T3), 1);
        let tied_second = put(&db, "a", Some(T3), 1);
        let other = put(&db, "b", Some(T1), 1);
        let need = |count| Need { count, bytes: 0 };
        assert_eq!(
            evict(&mut db, "a", need(1)),
            (true, vec![late, tied_first, tied_second])
        );
        assert_eq!(evict(&mut db, "a", need(2)), (true, vec![tied_second]));
        assert_eq!(kept(&db, "b"), [other]);
    }

    #[test]
    fn an_unhandled_delivery_is_never_removed_and_a_short_supply_removes_nothing() {
        let mut db = database();
        let pending = put(&db, "a", None, 5);
        let handled = put(&db, "a", Some(T1), 5);
        let need = Need { count: 3, bytes: 0 };
        assert_eq!(evict(&mut db, "a", need), (false, vec![pending, handled]));
    }

    #[test]
    fn a_receipt_removes_exactly_the_batch_and_none_when_it_needs_one_more() {
        let mut db = database();
        let all: Vec<i64> = (0..=BATCH).map(|_| put(&db, "a", Some(T1), 1)).collect();
        let need = |count| Need { count, bytes: 0 };
        assert_eq!(evict(&mut db, "a", need(BATCH + 1)), (false, all.clone()));
        assert_eq!(evict(&mut db, "a", need(BATCH)), (true, vec![all[500]]));
    }

    #[test]
    fn a_need_in_bytes_past_the_batch_removes_none() {
        let mut db = database();
        let all: Vec<i64> = (0..=BATCH).map(|_| put(&db, "a", Some(T1), 1)).collect();
        let need = Need {
            count: 0,
            bytes: BATCH + 1,
        };
        assert_eq!(evict(&mut db, "a", need), (false, all));
    }

    #[test]
    fn the_removal_stops_at_the_first_row_that_meets_both_the_count_and_the_bytes() {
        let rows = |charges: &[i64]| {
            charges
                .iter()
                .zip(1..)
                .map(|(charge, seq)| Ok((seq, *charge)))
                .collect::<Vec<rusqlite::Result<(i64, i64)>>>()
        };
        let take = |charges: &[i64], count, bytes| {
            let covered =
                covering(rows(charges).into_iter(), Need { count, bytes }, |_| true).unwrap();
            (covered.seqs, covered.met)
        };
        assert_eq!(take(&[5, 5, 5], 1, 0), (vec![1], true));
        assert_eq!(take(&[5, 5, 5], 1, 6), (vec![1, 2], true));
        assert_eq!(take(&[5, 5, 5], 1, 10), (vec![1, 2], true));
        assert_eq!(take(&[5, 5, 5], 3, 1), (vec![1, 2, 3], true));
        assert_eq!(take(&[5, 5], 4, 0), (vec![1, 2], false));
    }

    #[test]
    fn a_source_is_over_a_limit_by_its_count_or_its_bytes_and_only_when_it_holds_a_handled_delivery()
     {
        let db = database();
        put(&db, "count", None, 1);
        put(&db, "count", Some(T1), 1);
        put(&db, "count", Some(T1), 1);
        put(&db, "bytes", Some(T1), 10);
        put(&db, "within", Some(T1), 2);
        put(&db, "unhandled", None, 9);
        put(&db, "unhandled", None, 9);
        let tx = db.unchecked_transaction().unwrap();
        let over = over_limit(&tx, 2, 5).unwrap();
        let named: Vec<_> = over
            .iter()
            .map(|over| (over.source.as_str(), over.need))
            .collect();
        assert_eq!(
            named,
            [
                ("bytes", Need { count: 0, bytes: 5 }),
                ("count", Need { count: 1, bytes: 0 }),
            ]
        );
    }

    #[test]
    fn finding_the_sources_over_a_limit_reads_the_index_and_sorts_nothing() {
        let db = database();
        let plan: Vec<String> = db
            .prepare(&format!("EXPLAIN QUERY PLAN {OVER_LIMIT}"))
            .unwrap()
            .query_map([1, 1], |row| row.get(3))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(
            plan.iter()
                .any(|step| step.contains("USING COVERING INDEX inbound_deliveries_tally")),
            "{plan:?}"
        );
        assert!(
            plan.iter().all(|step| !step.contains("TEMP B-TREE")),
            "{plan:?}"
        );
    }

    #[test]
    fn choosing_the_oldest_handled_searches_the_source_by_index() {
        let db = database();
        let plan: Vec<String> = db
            .prepare(&format!("EXPLAIN QUERY PLAN {OLDEST_HANDLED}"))
            .unwrap()
            .query_map(["a"], |row| row.get(3))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(
            plan.iter()
                .any(|step| step.contains("USING COVERING INDEX") && step.contains("source=?")),
            "{plan:?}"
        );
        assert!(
            plan.iter().all(|step| !step.starts_with("SCAN")),
            "{plan:?}"
        );
    }
}
