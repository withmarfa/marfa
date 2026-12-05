//! Releasing a write a restored server lost: the release order of `device/restored-release-same`, `-exact`, `-merge` and `-copy`, and what each answer leaves.

use std::collections::HashSet;
use std::sync::atomic::AtomicBool;

use rusqlite::Connection;

use crate::catch_up::ask_unless_stopped;
use crate::error::CoreError;
use crate::http::{Answer, Http};
use crate::model::{
    BlockedReason, Draft, EdgeDraft, Edit, Item, ItemState, QueuedWrite, WriteKind,
};
use crate::store::restored::{Base, Phase, Receipt, Recovery};
use crate::store::{self};
use crate::wire::{WireItem, WireItemWithMetadata};
use crate::{Core, Result};

/// What the drain sends for a released recovery edit.
pub(crate) enum Decided {
    Send(String),
    /// `device/restored-release-same`: the server holds the content, so nothing is sent.
    Held,
}

/// The door a recovery edit goes through once decided.
pub(crate) fn phase(conn: &Connection, row: &QueuedWrite) -> Result<Option<Phase>> {
    let Some(recovery) = store::restored::recovery(conn, &row.id)? else {
        return Ok(None);
    };
    Ok(match row.kind {
        WriteKind::UpdateItem if recovery.copy.is_some() => Some(recovery.phase),
        WriteKind::UpdateEdge if recovery.phase == Phase::Gone => Some(Phase::Gone),
        _ => None,
    })
}

/// Decides a released recovery edit that has not been sent since it was decided; a send whose answer is unknown goes again as it was (`device/restored-release-uncertain`).
pub(crate) fn decide(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    row: &QueuedWrite,
) -> Result<Option<Decided>> {
    let Some(recovery) = store::restored::recovery(&*core.conn()?, &row.id)? else {
        return Ok(None);
    };
    if row.kind == WriteKind::UpdateEdge && recovery.phase == Phase::Gone {
        return edge_again(core, row);
    }
    let Some(copy) = recovery.copy.clone() else {
        return Ok(None);
    };
    if row.kind != WriteKind::UpdateItem || !store::unsent(&*core.conn()?, &row.id)? {
        return Ok(None);
    }
    let original = recovery.found_id.as_deref().unwrap_or(&copy.id);
    if recovery.phase == Phase::Copy {
        return Ok(Some(Decided::Send(copy_body(
            &copy,
            original,
            &recovery.copy_id,
        )?)));
    }
    if original != copy.id {
        return decide_found(core, http, stop, row, &copy, &recovery, original);
    }
    let Some((server, read)) = read_whole(http, stop, &copy.id)? else {
        return send(core, row, Phase::Create, create_body(&copy)?);
    };
    if server.fingerprint().is_some() && server.fingerprint() == copy.fingerprint() {
        held(core, row, &server, &read, None)?;
        return Ok(Some(Decided::Held));
    }
    if recovery.phase == Phase::Refused || server.state == ItemState::Trashed.as_str() {
        return send(
            core,
            row,
            Phase::Copy,
            copy_body(&copy, &copy.id, &recovery.copy_id)?,
        );
    }
    let receipts = store::restored::item_receipts(&*core.conn()?, &copy.id)?;
    let history = history(http, stop, &copy.id, server.version)?;
    let current = server.fingerprint().map(|print| (server.version, print));
    match chain_base(&receipts, current.as_ref(), &history) {
        Some(base) if Some(&base) == current.as_ref() => send(
            core,
            row,
            Phase::Exact,
            edit_body(&copy, &server, base, true)?,
        ),
        Some(base) if history.contains(&base) => send(
            core,
            row,
            Phase::Merge,
            edit_body(&copy, &server, base, false)?,
        ),
        _ => send(
            core,
            row,
            Phase::Copy,
            copy_body(&copy, &copy.id, &recovery.copy_id)?,
        ),
    }
}

// `device/restored-edge-gone`: the edge as the copy holds it, made again under its own ID.
fn edge_again(core: &Core, row: &QueuedWrite) -> Result<Option<Decided>> {
    let conn = core.conn()?;
    if !store::unsent(&conn, &row.id)? {
        return Ok(None);
    }
    let Some(edge) = row
        .edge_id
        .as_deref()
        .map(|id| store::edge_by_id(&conn, id))
        .transpose()?
        .flatten()
    else {
        return Ok(None);
    };
    let body = EdgeDraft {
        from_id: edge.from_id,
        to_id: edge.to_id,
        edge_type: edge.edge_type,
        properties: edge.properties,
        id: Some(edge.id.clone()),
    }
    .payload(&edge.id)?;
    store::set_unsent_payload(&conn, &row.id, &body)?;
    Ok(Some(Decided::Send(body)))
}

// `device/restored-original-found` for an item under another ID: the kept answers are about the copy's own ID, so they prove no base on it.
fn decide_found(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    row: &QueuedWrite,
    copy: &Item,
    recovery: &Recovery,
    found: &str,
) -> Result<Option<Decided>> {
    let Some((server, read)) = read_whole(http, stop, found)? else {
        store::restored::set_occupied(&*core.conn()?, &row.id, None)?;
        return send(core, row, Phase::Create, create_body(copy)?);
    };
    if server.fingerprint().is_some() && server.fingerprint() == copy.fingerprint() {
        held(core, row, &server, &read, Some(&copy.id))?;
        return Ok(Some(Decided::Held));
    }
    send(
        core,
        row,
        Phase::Copy,
        copy_body(copy, found, &recovery.copy_id)?,
    )
}

fn send(core: &Core, row: &QueuedWrite, phase: Phase, body: String) -> Result<Option<Decided>> {
    let conn = core.conn()?;
    store::restored::set_phase(&conn, &row.id, phase)?;
    store::set_unsent_payload(&conn, &row.id, &body)?;
    Ok(Some(Decided::Send(body)))
}

// Taken as an answer the server gave, so the copy shows the server's item and the write is done.
fn held(
    core: &Core,
    row: &QueuedWrite,
    server: &WireItem,
    read: &serde_json::Value,
    let_go: Option<&str>,
) -> Result<()> {
    let mut conn = core.conn()?;
    let catalog = crate::catalog::load(&conn)?;
    let tx = conn.transaction()?;
    let answer = read.to_string();
    store::record_verdict(
        &tx,
        &row.id,
        &store::Answered {
            verdict: crate::model::Verdict::Accepted,
            reason: None,
            answer: Some(&answer),
            conflicted_copy_id: None,
        },
    )?;
    store::take_server_item(&tx, server, None, &catalog)?;
    if let Some(id) = let_go {
        store::forget_item(&tx, id)?;
    }
    store::restored::forget_recovery(&tx, &row.id)?;
    tx.commit()?;
    Ok(())
}

/// The base of the earliest write the server lost, where the writes after the last one it holds form an unbroken chain from a proven base (`device/receipt-chain-broken`).
fn chain_base(
    receipts: &[Receipt],
    current: Option<&(i64, String)>,
    history: &HashSet<(i64, String)>,
) -> Option<(i64, String)> {
    let content: Vec<&Receipt> = receipts
        .iter()
        .filter(|receipt| {
            matches!(
                receipt.kind,
                Some(WriteKind::CreateItem | WriteKind::UpdateItem)
            )
        })
        .collect();
    let held = |receipt: &&Receipt| {
        receipt.content_answered().is_some_and(|(version, print)| {
            let answered = (version, print.to_string());
            current == Some(&answered) || history.contains(&answered)
        })
    };
    let lost_from = content.iter().rposition(held).map_or(0, |last| last + 1);
    let lost = &content[lost_from..];
    let first = lost.first()?;
    for pair in lost.windows(2) {
        let made_on = pair[0].content_answered()?;
        match &pair[1].base {
            Base::Proven {
                version,
                fingerprint,
            } if (*version, fingerprint.as_str()) == made_on => {}
            _ => return None,
        }
    }
    match &first.base {
        Base::Proven {
            version,
            fingerprint,
        } => Some((*version, fingerprint.clone())),
        Base::Absent | Base::Unproven => None,
    }
}

fn edit_body(copy: &Item, server: &WireItem, base: (i64, String), exact: bool) -> Result<String> {
    let server_tier = crate::model::Tier::parse_wire(server.tier.as_deref())?;
    let edit = Edit {
        properties: copy.properties.clone(),
        base_version: Some(base.0),
        source_id: copy
            .source_id
            .clone()
            .filter(|key| server.source_id.as_ref() != Some(key)),
        r#type: (copy.r#type != server.r#type).then(|| copy.r#type.clone()),
        tier: copy.tier.filter(|tier| server_tier != Some(*tier)),
        occurred_at: (copy.occurred_at != server.occurred_at).then(|| copy.occurred_at.clone()),
        clear_occurred_at: false,
        replace_properties: true,
        clear_properties: Vec::new(),
        exact,
    };
    let mut body: serde_json::Value = serde_json::from_str(&edit.payload(base.0)?)?;
    body["fingerprint"] = base.1.into();
    if exact {
        body["version_match"] = "exact".into();
    }
    Ok(body.to_string())
}

// `device/conflicted-copy-door`.
fn copy_body(copy: &Item, original: &str, copy_id: &str) -> Result<String> {
    let mut body = serde_json::json!({
        "conflicted_copy_of": original,
        "id": copy_id,
        "type": copy.r#type,
        "properties": copy.properties,
        "occurred_at": copy.occurred_at,
        "tags": copy.tags,
    });
    if let Some(tier) = copy.tier {
        body["tier"] = serde_json::to_value(tier)?;
    }
    Ok(body.to_string())
}

// `device/restored-original-absent`.
fn create_body(copy: &Item) -> Result<String> {
    let draft = Draft {
        r#type: copy.r#type.clone(),
        id: Some(copy.id.clone()),
        properties: copy.properties.clone(),
        tags: Vec::new(),
        tier: copy.tier,
        state: (copy.state == ItemState::Archived).then_some(ItemState::Archived),
        source: Some(copy.source.clone()),
        source_id: copy.source_id.clone(),
        occurred_at: Some(copy.occurred_at.clone()),
        capture_latitude: copy.capture_latitude,
        capture_longitude: copy.capture_longitude,
        edges: Default::default(),
        base_version: None,
    };
    let mut body: serde_json::Value = serde_json::from_str(&draft.payload(&copy.id)?)?;
    body["mode"] = "create_only".into();
    Ok(body.to_string())
}

fn read_item(http: &Http, stop: &AtomicBool, id: &str) -> Result<Option<WireItem>> {
    Ok(read_whole(http, stop, id)?.map(|(item, _)| item))
}

/// The item and the answer it came in.
fn read_whole(
    http: &Http,
    stop: &AtomicBool,
    id: &str,
) -> Result<Option<(WireItem, serde_json::Value)>> {
    let id = id.to_string();
    let read = ask_unless_stopped(stop, http, move |http| {
        http.read_whole_with(
            &["items", &id],
            &[("include", "metadata"), ("state", "any")],
        )
    })?;
    read.map(|answer| {
        let row: WireItemWithMetadata = serde_json::from_value(answer.clone())?;
        Ok((row.item, answer))
    })
    .transpose()
}

/// Every version before `before` the server's history holds, with its fingerprint.
fn history(
    http: &Http,
    stop: &AtomicBool,
    id: &str,
    before: i64,
) -> Result<HashSet<(i64, String)>> {
    let mut held = HashSet::new();
    let mut cursor: Option<String> = None;
    loop {
        let (id, after) = (id.to_string(), cursor.clone());
        let page = ask_unless_stopped(stop, http, move |http| {
            http.version_page(&id, after.as_deref())
        })?;
        let Some(page) = page else {
            return Ok(held);
        };

        for snapshot in &page.data {
            if snapshot.version >= before {
                return Ok(held);
            }
            if let Some(print) = snapshot.fingerprint() {
                held.insert((snapshot.version, print));
            }
        }
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => return Ok(held),
        }
    }
}

/// What a recovery write's answer leaves, where it differs from an ordinary write's.
pub(crate) enum Answered {
    /// Judged as the drain judges any write.
    Ordinary,
    /// Kept blocked `server_restored`.
    Blocked,
    /// Decided again and sent on a later pass under a fresh key.
    Again,
    /// The copy the server wrote, settled here.
    Copied,
    /// Kept blocked `server_restored` on the base the answer gave, settled here.
    Rebased,
}

pub(crate) fn answered(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    row: &QueuedWrite,
    answer: &std::result::Result<Answer, CoreError>,
) -> Result<Answered> {
    let Ok(answer) = answer else {
        return Ok(Answered::Ordinary);
    };
    let Some(recovery) = store::restored::recovery(&*core.conn()?, &row.id)? else {
        return Ok(Answered::Ordinary);
    };
    if answer.is_environmental() || answer.status == 401 || answer.status == 429 {
        return Ok(Answered::Ordinary);
    }
    let code = answer.code.as_str();
    if row.kind == WriteKind::UpdateEdge {
        let conn = core.conn()?;
        match (recovery.phase, answer.status, code) {
            // `device/restored-edge-gone`.
            (Phase::Kept, 404, "edge_not_found") => {
                store::restored::set_phase(&conn, &row.id, Phase::Gone)?;
                return Ok(Answered::Blocked);
            }
            // `device/restored-edge-gone-occupied`.
            (Phase::Gone, 409, "id_reused") | (Phase::Gone, 400, "edge_constraint_violation") => {
                return Ok(Answered::Blocked);
            }
            _ => {}
        }
    }
    if recovery.copy.is_none() {
        return lifecycle_or_edge(core, http, stop, row, answer, code);
    }
    let conn = core.conn()?;
    let set = |phase| store::restored::set_phase(&conn, &row.id, phase);
    match (recovery.phase, answer.is_success(), answer.status, code) {
        (Phase::Exact | Phase::Merge | Phase::Create, true, ..) => {
            store::restored::forget_recovery(&conn, &row.id)?;
            Ok(Answered::Ordinary)
        }
        (Phase::Copy, true, ..) => {
            drop(conn);
            copied(core, http, stop, row, &recovery, answer)?;
            Ok(Answered::Copied)
        }
        // `device/restored-release-collision`.
        (Phase::Exact | Phase::Merge, false, 409, "version_conflict" | "ancestor_unavailable") => {
            set(Phase::Copy)?;
            again(&conn, row)
        }
        (Phase::Exact | Phase::Merge, false, 404, _) => {
            set(Phase::Gone)?;
            Ok(Answered::Blocked)
        }
        (Phase::Create, false, 409, "item_exists" | "id_reused")
        | (Phase::Create, false, 403, "type_not_permitted") => {
            let found = (code == "item_exists")
                .then(|| existing_id(&answer.body))
                .flatten();
            store::restored::set_occupied(&conn, &row.id, found.as_deref())?;
            Ok(Answered::Blocked)
        }
        (Phase::Copy, false, 409, "id_reused") => {
            store::restored::fresh_copy_id(&conn, &row.id)?;
            again(&conn, row)
        }
        (Phase::Copy, false, 409, "idempotency_key_in_flight") => Ok(Answered::Ordinary),
        (Phase::Copy, false, 400..=499, _) => Ok(Answered::Blocked),
        (Phase::Exact | Phase::Merge | Phase::Create, false, 400..=499, _) => {
            if !matches!(code, "idempotency_key_in_flight") {
                set(Phase::Refused)?;
                return Ok(Answered::Blocked);
            }
            Ok(Answered::Ordinary)
        }
        _ => Ok(Answered::Ordinary),
    }
}

fn existing_id(body: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()?
        .get("error")?
        .get("details")?
        .get("existing_id")?
        .as_str()
        .map(str::to_string)
}

fn again(conn: &Connection, row: &QueuedWrite) -> Result<Answered> {
    store::restored::send_afresh(conn, &row.id)?;
    Ok(Answered::Again)
}

// The copy is a new item; the original is taken as the server holds it (`device/restored-release-copy`).
fn copied(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    row: &QueuedWrite,
    recovery: &Recovery,
    answer: &Answer,
) -> Result<()> {
    let elsewhere = recovery
        .found_id
        .as_deref()
        .filter(|found| recovery.copy.as_ref().is_some_and(|copy| copy.id != *found));
    let original = match (elsewhere, &recovery.copy) {
        (Some(found), _) => read_item(http, stop, found)?,
        (None, Some(copy)) => read_item(http, stop, &copy.id)?,
        (None, None) => None,
    };
    let written: Option<WireItem> = serde_json::from_str::<serde_json::Value>(&answer.body)
        .ok()
        .and_then(|body| serde_json::from_value(body.get("item")?.clone()).ok());
    let mut conn = core.conn()?;
    let catalog = crate::catalog::load(&conn)?;
    let tx = conn.transaction()?;
    store::record_verdict(
        &tx,
        &row.id,
        &store::Answered {
            verdict: crate::model::Verdict::Conflicted,
            reason: None,
            answer: Some(&answer.body),
            conflicted_copy_id: Some(&recovery.copy_id),
        },
    )?;
    if let Some(written) = &written {
        let tags = recovery
            .copy
            .as_ref()
            .map(|copy| {
                let mut tags = copy.tags.clone();
                tags.push("conflicted-copy".into());
                tags
            })
            .unwrap_or_default();
        store::upsert_item(
            &tx,
            written,
            Some(&tags),
            &catalog.indexing(&written.r#type),
        )?;
    }
    if let Some(original) = &original {
        store::take_server_item(&tx, original, None, &catalog)?;
    }
    if let (Some(_), Some(copy)) = (elsewhere, &recovery.copy) {
        store::forget_item(&tx, &copy.id)?;
    }
    store::restored::forget_recovery(&tx, &row.id)?;
    tx.commit()?;
    Ok(())
}

// `device/restored-lifecycle-changed`, `-changed-base`, `device/restored-edge-changed` and `-changed-base`.
fn lifecycle_or_edge(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    row: &QueuedWrite,
    answer: &Answer,
    code: &str,
) -> Result<Answered> {
    let lifecycle = matches!(
        row.kind,
        WriteKind::TransitionItem | WriteKind::RestoreItem | WriteKind::TrashNamedItem
    );
    let changed = match row.kind {
        _ if lifecycle => {
            matches!(
                (answer.status, code),
                (409, "version_conflict" | "state_conflict")
            ) || (row.kind == WriteKind::RestoreItem
                && (answer.status, code) == (400, "invalid_transition"))
        }
        WriteKind::UpdateEdge | WriteKind::DeleteEdge => {
            (answer.status, code) == (409, "version_conflict")
        }
        _ => false,
    };
    if !changed {
        if answer.is_success() {
            store::restored::forget_recovery(&*core.conn()?, &row.id)?;
        }
        return Ok(Answered::Ordinary);
    }
    let current = serde_json::from_str::<serde_json::Value>(&answer.body)
        .ok()
        .and_then(|body| body.get("current").cloned());
    if lifecycle {
        let item =
            match current.and_then(|current| serde_json::from_value::<WireItem>(current).ok()) {
                Some(item) => Some(item),
                None => match row.item_id.as_deref() {
                    Some(id) => read_item(http, stop, id)?,
                    None => None,
                },
            };
        return rebase_lifecycle(core, row, answer, item.as_ref());
    }
    let Some(edge) =
        current.and_then(|current| serde_json::from_value::<crate::wire::WireEdge>(current).ok())
    else {
        return Ok(Answered::Blocked);
    };
    rebased(core, row, answer, |tx| {
        store::set_base(tx, &row.id, edge.version, Some(&edge.fingerprint()))?;
        let mut body = row.body.clone();
        if let Some(object) = body.as_object_mut() {
            object.remove("fingerprint");
            if object.contains_key("version") {
                object.insert("version".into(), edge.version.into());
            }
        }
        store::set_payload(tx, &row.id, &body.to_string())
    })
}

// The new base and the blocked verdict are one step, so the drain never settles a write it no longer holds as sent.
fn rebased(
    core: &Core,
    row: &QueuedWrite,
    answer: &Answer,
    rebase: impl FnOnce(&Connection) -> Result<()>,
) -> Result<Answered> {
    let mut conn = core.conn()?;
    let tx = conn.transaction()?;
    rebase(&tx)?;
    store::restored::set_rebased(&tx, &row.id)?;
    store::record_verdict(
        &tx,
        &row.id,
        &store::Answered {
            verdict: crate::model::Verdict::Blocked,
            reason: Some(BLOCKED.as_str()),
            answer: Some(&answer.body),
            conflicted_copy_id: None,
        },
    )?;
    tx.commit()?;
    Ok(Answered::Rebased)
}

fn rebase_lifecycle(
    core: &Core,
    row: &QueuedWrite,
    answer: &Answer,
    item: Option<&WireItem>,
) -> Result<Answered> {
    let Some(item) = item else {
        return Ok(Answered::Blocked);
    };
    rebased(core, row, answer, |tx| rebase_lifecycle_in(tx, row, item))
}

fn rebase_lifecycle_in(conn: &Connection, row: &QueuedWrite, item: &WireItem) -> Result<()> {
    store::set_base(conn, &row.id, item.version, item.fingerprint().as_deref())?;
    let mut body = row.body.clone();
    if let Some(object) = body.as_object_mut() {
        object.remove("fingerprint");
        if object.contains_key("from") {
            object.insert("from".into(), item.state.clone().into());
        }
        if object.contains_key("version") {
            object.insert("version".into(), item.version.into());
        }
    }
    store::set_payload(conn, &row.id, &body.to_string())
}

/// The reason a blocked recovery write carries.
pub(crate) const BLOCKED: BlockedReason = BlockedReason::ServerRestored;
