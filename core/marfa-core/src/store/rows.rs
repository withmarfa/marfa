use super::Cached;
use super::attachments::{attachments_before, attachments_changed};
use super::index::{index_row, reindex_item};
use super::laying::{readdress_edge_writes, record_refusal};
use super::marks::{item_held, pinned, purged_key, unpin};
use super::meta::{META_SLICE_EDGE_TYPES, meta_get, meta_set};
use super::queue::{edge_write_waits, read_writes, refollow, waiting_writes};
use super::reads::edge_ends;
use super::stamps::{beneath_row, drop_beneath, keep_beneath_item, settle_read_back};
use super::under_key::readdress_shown;
use super::verdicts::{Answered, payload_of, record_verdict};
use crate::error::CoreError;
use crate::model::{
    BlockedReason, ItemState, QueuedWrite, Subject, Verdict, WriteKind, projected_edge_id,
};
use crate::wire::{WireEdge, WireItem};
use marfa_rules::catalog::Indexing;
use marfa_rules::number;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use serde_json::Value;

macro_rules! upsert_item_sql {
    ($server:literal) => {
        concat!(
            "INSERT INTO items (id, type, state, tier, version, schema_version, source, source_id, occurred_at, created_at, updated_at, properties, capture_latitude, capture_longitude, trashed_at, read_only, restored_at, server_last_activity_at, last_activity_at, read_only_marked, read_only_reason)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, coalesce(?16, 0), ?17, coalesce(nullif(?18, ''), ?11),
           max(coalesce(nullif(?18, ''), ?11), coalesce((SELECT max(queued_at) FROM waiting_activity WHERE item_id = ?1), '')), ?19, ?20)
         ON CONFLICT (id) DO UPDATE SET
           type = excluded.type, state = excluded.state, tier = excluded.tier,
           version = excluded.version, schema_version = excluded.schema_version,
           source = excluded.source, source_id = excluded.source_id,
           occurred_at = excluded.occurred_at, created_at = excluded.created_at,
           updated_at = excluded.updated_at, properties = excluded.properties,
           capture_latitude = excluded.capture_latitude,
           capture_longitude = excluded.capture_longitude,
           trashed_at = excluded.trashed_at,
           read_only = coalesce(?16, read_only),
           read_only_marked = excluded.read_only_marked,
           read_only_reason = excluded.read_only_reason,
           restored_at = excluded.restored_at,
           server_last_activity_at = ",
            $server,
            ",
           last_activity_at = max(",
            $server,
            ", coalesce((SELECT max(queued_at) FROM waiting_activity WHERE item_id = ?1), ''))"
        )
    };
}

/// For an item this device lays or makes: an item held keeps the server's `last_activity_at`; a new one takes the given item's.
pub fn upsert_item(
    conn: &Connection,
    item: &WireItem,
    tags: Option<&[String]>,
    indexing: &Indexing,
) -> Result<(), CoreError> {
    upsert_any_item(
        conn,
        item,
        tags,
        indexing,
        upsert_item_sql!("server_last_activity_at"),
    )
}

/// For an item as the server answered it: a new version replaces the server's `last_activity_at` held, the same version takes the later.
/// At one version a time equal to the `updated_at` held is the floor or an upgrade's stand-in, so it gives way to the other.
pub fn upsert_served_item(
    conn: &Connection,
    item: &WireItem,
    tags: Option<&[String]>,
    indexing: &Indexing,
) -> Result<(), CoreError> {
    upsert_any_item(
        conn,
        item,
        tags,
        indexing,
        upsert_item_sql!(
            "CASE WHEN excluded.version <> version
                   OR server_last_activity_at = updated_at
              THEN excluded.server_last_activity_at
              WHEN excluded.server_last_activity_at = excluded.updated_at
                   AND excluded.updated_at = updated_at
              THEN server_last_activity_at
              ELSE max(server_last_activity_at, excluded.server_last_activity_at) END"
        ),
    )
}

fn upsert_any_item(
    conn: &Connection,
    item: &WireItem,
    tags: Option<&[String]>,
    indexing: &Indexing,
    sql: &str,
) -> Result<(), CoreError> {
    ItemState::from_str_checked(&item.state)?;
    if let Some(served) = &item.fingerprint {
        super::note_fingerprint_answered(conn, served.is_some())?;
    }
    crate::body::rule::rows_changed(conn)?;
    crate::body::rule::item_changing(conn, &item.id, Some(item))?;
    let before = attachments_before(conn, &[&item.id])?;
    // An answer that carries a reason says `true` for the mark whatever the
    // part for the source and type is, so that part is kept as held.
    let marked = item.read_only && item.read_only_reason.is_some();
    let source_and_type = (!marked).then_some(item.read_only);
    conn.prepare_cached(sql)?.execute(params![
        item.id,
        item.r#type,
        item.state,
        item.tier,
        item.version,
        item.schema_version,
        item.source,
        item.source_id,
        item.occurred_at,
        item.created_at,
        item.updated_at,
        number::object(&item.properties),
        item.capture_latitude,
        item.capture_longitude,
        item.trashed_at,
        source_and_type,
        item.restored_at,
        item.last_activity_at,
        marked,
        item.read_only_reason,
    ])?;
    if let Some(tags) = tags {
        conn.prepare_cached("DELETE FROM tags WHERE item_id = ?1")?
            .execute([&item.id])?;
        let mut insert = conn.prepare_cached(
            "INSERT OR IGNORE INTO tags (item_id, tag, position) VALUES (?1, ?2, ?3)",
        )?;
        for (position, tag) in (0_i64..).zip(tags) {
            insert.execute(params![item.id, tag, position])?;
        }
    }
    let seq: i64 = conn
        .prepare_cached("SELECT seq FROM items WHERE id = ?1")?
        .query_row([&item.id], |row| row.get(0))?;
    index_row(conn, seq, &item.id, &item.state, &item.properties, indexing)?;
    attachments_changed(conn, &[&item.id], before)
}

pub(crate) struct Moved {
    pub(crate) held: bool,
    pub(crate) shown: bool,
}

/// Moves the server's `last_activity_at` held for the item to `at` if later.
pub(crate) fn move_last_activity(
    conn: &Connection,
    item: &str,
    at: &str,
) -> Result<Moved, CoreError> {
    conn.prepare_cached(
        "UPDATE beneath SET row = json_set(row, '$.last_activity_at', ?2)
          WHERE subject = 'item' AND id = ?1 AND json_valid(row)
            AND json_extract(row, '$.last_activity_at') < ?2",
    )?
    .execute(params![item, at])?;
    let held = conn
        .prepare_cached(
            "UPDATE items SET server_last_activity_at = ?2
              WHERE id = ?1 AND server_last_activity_at < ?2",
        )?
        .execute(params![item, at])?
        > 0;
    let shown = held
        && conn
            .prepare_cached(
                "UPDATE items SET last_activity_at = max(server_last_activity_at,
                   coalesce((SELECT max(queued_at) FROM waiting_activity WHERE item_id = ?1), ''))
                  WHERE id = ?1 AND last_activity_at IS NOT max(server_last_activity_at,
                   coalesce((SELECT max(queued_at) FROM waiting_activity WHERE item_id = ?1), ''))",
            )?
            .execute([item])?
            > 0;
    Ok(Moved { held, shown })
}

pub(crate) fn server_last_activity(
    conn: &Connection,
    item: &str,
) -> Result<Option<String>, CoreError> {
    Ok(conn
        .prepare_cached("SELECT server_last_activity_at FROM items WHERE id = ?1")?
        .query_row([item], |row| row.get(0))
        .optional()?)
}

pub fn adopt_answered_id(conn: &Connection, local: &str, answered: &str) -> Result<(), CoreError> {
    if local == answered {
        return Ok(());
    }
    let before = attachments_before(conn, &[local, answered])?;
    crate::folder::state::adopt_record(conn, local, answered)?;
    redraw_edges_of_creates(conn, local, answered)?;
    crate::folder::shown::adopt(conn, local, answered)?;
    conn.execute_cached(
        "DELETE FROM items_fts WHERE rowid IN (SELECT seq FROM items WHERE id = ?1)",
        [local],
    )?;
    conn.execute_cached("DELETE FROM tags WHERE item_id = ?1", [local])?;
    conn.execute_cached("DELETE FROM items WHERE id = ?1", [local])?;
    for statement in [
        "UPDATE edges SET from_id = ?2 WHERE from_id = ?1",
        "UPDATE edges SET to_id = ?2 WHERE to_id = ?1",
        "UPDATE queue SET item_id = ?2 WHERE item_id = ?1 AND
         (sent = 0 OR (kind = 'create_item' AND verdict IN ('accepted', 'merged', 'conflicted', 'refused')))",
        "UPDATE queue SET to_id = ?2 WHERE to_id = ?1 AND sent = 0",
        "UPDATE body_checks SET item_id = ?2 WHERE item_id = ?1",
        "UPDATE body_edges SET item_id = ?2 WHERE item_id = ?1",
        "UPDATE body_edges SET other_id = ?2 WHERE other_id = ?1",
        "UPDATE body_names SET other_id = ?2 WHERE other_id = ?1",
        "UPDATE folder_files SET item_id = ?2 WHERE item_id = ?1",
        "UPDATE OR REPLACE folder_journal SET item_id = ?2 WHERE item_id = ?1",
        "UPDATE rows_laid SET item_id = ?2 WHERE item_id = ?1",
    ] {
        conn.execute(statement, params![local, answered])?;
    }
    crate::tables::drop_item(conn, local)?;
    if conn.query_row_cached(
        "SELECT EXISTS (SELECT 1 FROM body_names WHERE item_id = ?1)",
        [local],
        |row| row.get(0),
    )? {
        conn.execute_cached("DELETE FROM body_names WHERE item_id = ?1", [answered])?;
        conn.execute_cached(
            "UPDATE body_names SET item_id = ?2 WHERE item_id = ?1",
            params![local, answered],
        )?;
    }
    let carried = pinned(conn, local)?;
    if conn.execute_cached(
        "UPDATE OR IGNORE pins SET item_id = ?2 WHERE item_id = ?1",
        params![local, answered],
    )? > 0
    {
        crate::reach::pins_changed(conn)?;
    }
    unpin(conn, local)?;
    // The create's pin is somebody's own on the row it lands on, so the
    // release of a pin the body rule or a folder line made there must not
    // take it.
    if carried {
        conn.execute_cached("DELETE FROM body_pins WHERE item_id = ?1", [answered])?;
        crate::folder::state::disown_edge_end(conn, answered)?;
    }
    drop_beneath(conn, Subject::Item, local)?;
    if super::trashed_alone(conn, local)? {
        super::note_trash_scope(conn, answered, WriteKind::TrashNamedItem)?;
    }
    settle_read_back(conn, Subject::Item, local)?;
    // The writes just moved onto `answered` wait on the row as the copy
    // holds it now, which nothing has laid them over yet.
    if beneath_row(conn, Subject::Item, answered)?.is_none() {
        keep_beneath_item(conn, answered, None)?;
    }
    // Unsent blocked/dead work needs the same identity as its columns.
    // Once sent, both the request body and its addressed row keep their
    // original meaning under the original idempotency key.
    let mut edges = conn.prepare(
        "SELECT id, payload FROM queue WHERE kind IN ('create_edge', 'update_edge') AND sent = 0
         AND (verdict IS NULL OR verdict IN ('blocked', 'dead', 'refused'))",
    )?;
    let waiting: Vec<(String, String)> = edges
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (id, payload) in waiting {
        let mut body: Value = serde_json::from_str(&payload)?;
        let mut moved = false;
        for endpoint in ["from_id", "to_id"] {
            if body.get(endpoint).and_then(Value::as_str) == Some(local) {
                body[endpoint] = Value::String(answered.to_string());
                moved = true;
            }
        }
        if moved {
            conn.execute_cached(
                "UPDATE queue SET payload = ?2 WHERE id = ?1",
                params![id, body.to_string()],
            )?;
        }
    }
    attachments_changed(conn, &[local, answered], before)
}

/// Draws the edges other creates carry to `answered`, and gives each edge shown
/// for a create the id its ends make now. The ends are read from the create: a
/// waiting write can have moved the edge the copy shows, or removed it.
fn redraw_edges_of_creates(
    conn: &Connection,
    local: &str,
    answered: &str,
) -> Result<(), CoreError> {
    let creates = read_writes(
        conn,
        "WHERE kind = ?1 AND (item_id = ?2 OR (sent = 0
         AND (verdict IS NULL OR verdict IN ('blocked', 'dead', 'refused'))))",
        [WriteKind::CreateItem.as_str(), local],
    )?;
    let adopted = |end: &str| if end == local { answered } else { end }.to_string();
    for create in creates {
        let Some(source) = create.item_id.as_deref() else {
            continue;
        };
        readdress_shown(conn, &create.id, local, answered)?;
        let mut body: Value = serde_json::from_str(&payload_of(conn, &create.id)?)?;
        let Some(edges) = body.get_mut("edges").and_then(Value::as_object_mut) else {
            continue;
        };
        let mut redrawn = false;
        for (edge_type, targets) in edges {
            for end in targets.as_array_mut().into_iter().flatten() {
                let Some(target) = end.as_str().map(str::to_string) else {
                    continue;
                };
                if source != local && target != local {
                    continue;
                }
                let shown = projected_edge_id(source, edge_type, &target);
                let renamed = projected_edge_id(&adopted(source), edge_type, &adopted(&target));
                redraw_edge(conn, &shown, &renamed, adopted)?;
                if target == local {
                    *end = Value::String(answered.to_string());
                    redrawn = true;
                }
            }
        }
        if redrawn {
            conn.execute_cached(
                "UPDATE queue SET payload = ?2 WHERE id = ?1",
                params![create.id, body.to_string()],
            )?;
        }
    }
    Ok(())
}

// Gives the edge `shown` for a create, and its waiting writes, another ID and the ends `adopted` gives.
pub(super) fn redraw_edge(
    conn: &Connection,
    shown: &str,
    renamed: &str,
    adopted: impl Fn(&str) -> String,
) -> Result<(), CoreError> {
    if let Some(edge) = edge_ends(conn, shown)? {
        let mut wire = edge.as_wire();
        wire.from_id = adopted(&wire.from_id);
        wire.to_id = adopted(&wire.to_id);
        wire.id = renamed.to_string();
        forget_edge(conn, shown)?;
        upsert_edge(conn, &wire)?;
    }
    readdress_edge_writes(conn, shown, renamed, None)?;
    Ok(())
}

/// Moves the copy onto `answered`, the held row a refused create's natural key resolved, and returns the dependent writes it refused. Only writes
/// that add (a tag, an edge, an edge's end moved to it, an item drawn to it)
/// carry over: any other was made against this device's row and would act on
/// another device's.
pub fn land_on_held_row(
    conn: &Connection,
    create: &QueuedWrite,
    answered: &str,
) -> Result<Vec<(QueuedWrite, String)>, CoreError> {
    let Some(local) = create.item_id.as_deref() else {
        return Ok(Vec::new());
    };
    let mut refused = Vec::new();
    for row in waiting_writes(conn)? {
        if !row.depends_on.contains(&create.id) {
            continue;
        }
        let replaces = match row.kind {
            WriteKind::AddTag
            | WriteKind::CreateEdge
            | WriteKind::UpdateEdge
            | WriteKind::CreateItem
            | WriteKind::WriteRows => false,
            WriteKind::UpdateItem
            | WriteKind::DeleteItem
            | WriteKind::TrashNamedItem
            | WriteKind::RestoreItem
            | WriteKind::TransitionItem
            | WriteKind::ReplaceTags
            | WriteKind::RemoveTag
            | WriteKind::WriteExtension
            | WriteKind::DeleteExtension => true,
            WriteKind::DeleteEdge | WriteKind::UploadBlob | WriteKind::UndoRows => true,
        };
        if replaces {
            let reason = format!(
                "the create it waited on was refused because {answered} already holds its natural key, \
                 and this {} was made against a row the server never made",
                row.kind
            );
            record_refusal(conn, &row, &reason, None, false)?;
            refused.push((row, reason));
            continue;
        }
        let still: Vec<&String> = row
            .depends_on
            .iter()
            .filter(|held| **held != create.id)
            .collect();
        conn.execute_cached(
            "UPDATE queue SET depends_on = ?2 WHERE id = ?1",
            params![
                row.id,
                if still.is_empty() {
                    None
                } else {
                    Some(serde_json::to_string(&still)?)
                }
            ],
        )?;
    }
    adopt_answered_id(conn, local, answered)?;
    refollow(conn, answered, &create.id)?;
    Ok(refused)
}

pub fn block_creates_naming(conn: &Connection, source: &str) -> Result<Vec<String>, CoreError> {
    let mut blocked = Vec::new();
    for row in read_writes(
        conn,
        "WHERE verdict IS NULL AND kind = ?1",
        [WriteKind::CreateItem.as_str()],
    )? {
        let payload: Value = serde_json::from_str(&payload_of(conn, &row.id)?)?;
        if payload.get("source").and_then(Value::as_str) != Some(source) {
            continue;
        }
        record_verdict(
            conn,
            &row.id,
            &Answered {
                verdict: Verdict::Blocked,
                reason: Some(BlockedReason::CredentialRefused.as_str()),
                answer: None,
                conflicted_copy_id: None,
            },
        )?;
        blocked.push(row.id);
    }
    Ok(blocked)
}

/// The purge of a pinned row, or of a conflicted copy an answer named, is
/// remembered, even past a later pin of the gone row, so whatever pinned or
/// named it can tell a purge from a row it can no longer read;
/// `forget_purged` lets it go.
pub fn purge_item(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    // Even an unheld row may be on its way in an outstanding door readback.
    crate::reach::purged(conn)?;
    let unpinned = unpin(conn, id)?;
    if unpinned || super::restored::is_answered_copy(conn, id)? {
        meta_set(conn, &purged_key(id), "true")?;
    }
    super::restored::copy_purged(conn, id)?;
    crate::folder::shown::forget(conn, id)?;
    super::own_text::forget_own_text_of(conn, id)?;
    crate::folder::descent_broken(conn, id)?;
    let removed = remove_item(conn, id, "from_id = ?1 OR to_id = ?1", &[])?;
    Ok(removed || unpinned)
}

pub fn evict_item(conn: &Connection, id: &str, whole: &[String]) -> Result<bool, CoreError> {
    crate::body::rule::rows_changed(conn)?;
    crate::body::rule::item_changing(conn, id, None)?;
    let kept = vec!["?"; whole.len()].join(", ");
    let waits =
        format!("id NOT IN (SELECT edge_id FROM queue WHERE edge_id IS NOT NULL AND {WAITING})");
    let edges = if whole.is_empty() {
        format!("from_id = ?1 AND {waits}")
    } else {
        format!("from_id = ?1 AND edge_type NOT IN ({kept}) AND {waits}")
    };
    remove_item(conn, id, &edges, whole)
}

pub(super) const WAITING: &str = "(verdict IS NULL OR verdict IN ('blocked', 'dead'))";

pub(super) fn remove_item(
    conn: &Connection,
    id: &str,
    edges: &str,
    kept: &[String],
) -> Result<bool, CoreError> {
    let before = attachments_before(conn, &[id])?;
    crate::reach::forget_listed(conn, id)?;
    drop_beneath(conn, Subject::Item, id)?;
    conn.execute_cached(
        "DELETE FROM items_fts WHERE rowid IN (SELECT seq FROM items WHERE id = ?1)",
        [id],
    )?;
    conn.execute_cached("DELETE FROM tags WHERE item_id = ?1", [id])?;
    // An edge hidden behind this device's own waiting delete is in
    // `beneath` alone, and leaves with the row all the same. An edge still in
    // `edges` is matched by its ends there, which a waiting write may have
    // moved, never by the ones `beneath` recorded.
    let leaving: Vec<String> = conn
        .prepare(&format!(
            "SELECT id FROM (
               SELECT id, from_id, to_id, edge_type FROM edges
               UNION
               SELECT id, json_extract(row, '$.from_id') AS from_id,
                      json_extract(row, '$.to_id') AS to_id,
                      json_extract(row, '$.edge_type') AS edge_type
                 FROM beneath
                WHERE subject = 'edge' AND id NOT IN (SELECT id FROM edges)
             ) WHERE {edges}"
        ))?
        .query_map(
            params_from_iter(std::iter::once(id).chain(kept.iter().map(String::as_str))),
            |row| row.get(0),
        )?
        .collect::<Result<_, _>>()?;
    let mut changed = false;
    for edge in leaving {
        changed |= forget_edge(conn, &edge)?;
    }
    let removed = conn.execute_cached("DELETE FROM items WHERE id = ?1", [id])? > 0;
    // Even an unheld row may be on its way in a read that is out.
    crate::reach::let_go(conn)?;
    super::forget_made(conn, id)?;
    crate::tables::drop_item(conn, id)?;
    attachments_changed(conn, &[id], before)?;
    Ok(removed || changed)
}

pub fn whole_edge_types(conn: &Connection) -> Result<Vec<String>, CoreError> {
    match meta_get(conn, META_SLICE_EDGE_TYPES)? {
        Some(json) => Ok(serde_json::from_str(&json)?),
        None => Ok(Vec::new()),
    }
}

pub fn takes_edge(
    conn: &Connection,
    from_id: &str,
    edge_type: &str,
    whole: &[String],
) -> Result<bool, CoreError> {
    Ok(whole.iter().any(|held| held == edge_type) || item_held(conn, from_id)?)
}

// As `takes_edge`, and a pin not filled yet is about to hold its item.
pub(crate) fn keeps_edge(
    conn: &Connection,
    from_id: &str,
    edge_type: &str,
    whole: &[String],
) -> Result<bool, CoreError> {
    Ok(takes_edge(conn, from_id, edge_type, whole)? || pinned(conn, from_id)?)
}

pub fn let_go_of_untaken_edge(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    let Some(edge) = edge_ends(conn, id)? else {
        return Ok(false);
    };
    if keeps_edge(
        conn,
        &edge.from_id,
        &edge.edge_type,
        &whole_edge_types(conn)?,
    )? || edge_write_waits(conn, id)?
    {
        return Ok(false);
    }
    forget_edge(conn, id)
}

pub fn upsert_edge(conn: &Connection, edge: &WireEdge) -> Result<(), CoreError> {
    crate::body::rule::edge_changing(conn, edge)?;
    let mut ends = edge_sources(conn, &edge.id)?;
    ends.push(edge.from_id.clone());
    let ends: Vec<&str> = ends.iter().map(String::as_str).collect();
    let before = attachments_before(conn, &ends)?;
    conn.prepare_cached(
        "INSERT INTO edges (id, from_id, to_id, edge_type, properties, version, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT (id) DO UPDATE SET
           from_id = excluded.from_id, to_id = excluded.to_id,
           edge_type = excluded.edge_type, properties = excluded.properties,
           version = excluded.version, created_at = excluded.created_at,
           updated_at = excluded.updated_at",
    )?
    .execute(params![
            edge.id,
            edge.from_id,
            edge.to_id,
            edge.edge_type,
            number::object(&edge.properties),
            edge.version,
            edge.created_at,
            edge.updated_at,
    ])?;
    attachments_changed(conn, &ends, before)
}

fn edge_sources(conn: &Connection, id: &str) -> Result<Vec<String>, CoreError> {
    let mut statement = conn.prepare_cached("SELECT from_id FROM edges WHERE id = ?1")?;
    let found = statement
        .query_map([id], |row| row.get(0))?
        .collect::<Result<Vec<String>, _>>()?;
    Ok(found)
}

pub fn delete_edge(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    crate::body::rule::edge_leaving(conn, id)?;
    let ends = edge_sources(conn, id)?;
    let ends: Vec<&str> = ends.iter().map(String::as_str).collect();
    let before = attachments_before(conn, &ends)?;
    let deleted = conn.execute_cached("DELETE FROM edges WHERE id = ?1", [id])? > 0;
    attachments_changed(conn, &ends, before)?;
    Ok(deleted)
}

pub fn forget_edge(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    drop_beneath(conn, Subject::Edge, id)?;
    delete_edge(conn, id)
}

/// Each tag the item does not hold goes last, as the server places it.
pub fn add_tags(conn: &Connection, item_id: &str, tags: &[String]) -> Result<(), CoreError> {
    let mut insert = conn.prepare_cached(
        "INSERT OR IGNORE INTO tags (item_id, tag, position)
         SELECT ?1, ?2, coalesce(max(position) + 1, 0) FROM tags WHERE item_id = ?1",
    )?;
    for tag in tags {
        insert.execute(params![item_id, tag])?;
    }
    Ok(())
}

pub fn tag_count(conn: &Connection, item_id: &str) -> Result<usize, CoreError> {
    let count: i64 = conn.query_row_cached(
        "SELECT COUNT(*) FROM tags WHERE item_id = ?1",
        [item_id],
        |row| row.get(0),
    )?;
    Ok(usize::try_from(count).unwrap_or(usize::MAX))
}

pub fn remove_tag(conn: &Connection, item_id: &str, tag: &str) -> Result<(), CoreError> {
    conn.execute_cached(
        "DELETE FROM tags WHERE item_id = ?1 AND tag = ?2",
        params![item_id, tag],
    )?;
    Ok(())
}

pub fn replace_tags(conn: &Connection, item_id: &str, tags: &[String]) -> Result<(), CoreError> {
    conn.execute_cached("DELETE FROM tags WHERE item_id = ?1", [item_id])?;
    add_tags(conn, item_id, tags)
}

/// The version and the time are the server's, untouched: a row the server
/// writes after this is ordered against them (`Stamp`).
pub fn set_item_state(
    conn: &Connection,
    id: &str,
    state: ItemState,
    at: &str,
) -> Result<bool, CoreError> {
    crate::body::rule::rows_changed(conn)?;
    crate::body::rule::item_changing(conn, id, None)?;
    let before = attachments_before(conn, &[id])?;
    let changed = conn.execute_cached(
        "UPDATE items SET state = ?2,
           trashed_at = CASE
             WHEN ?2 = 'trashed' THEN CASE WHEN state = 'trashed' THEN trashed_at ELSE ?3 END
             WHEN state = 'trashed' THEN NULL
             ELSE trashed_at
           END,
           restored_at = CASE
             WHEN state = 'trashed' AND ?2 <> 'trashed' THEN ?3
             ELSE restored_at
           END
         WHERE id = ?1",
        params![id, state.as_str(), at],
    )?;
    attachments_changed(conn, &[id], before)?;
    if changed > 0 {
        reindex_item(conn, id)?;
    }
    Ok(changed > 0)
}
